//! A company's channels, in Companies mode: the sidebar's Channels, a channel's page (its posts
//! by day, a thread open at the side, the composer with its @ picker) and New channel.
//!
//! Posts are read off the UI thread, again only when `messages.jsonl` changed (a woken worker
//! answers through `loomfox channel post`, not through the app). Your @-mention of a worker
//! with no run going wakes it (`loomfox_host::summon`), also off the UI thread; while that run
//! hasn't answered or ended, the channel says the worker is reading the thread.

use std::collections::BTreeSet;
use std::ops::Range;
use std::time::SystemTime;

use gpui::{Animation, AnimationExt, AnyElement, App, Context, Entity, Focusable, FontWeight, SharedString, StyledText, Window, div, img, prelude::*, px};
use crate::shell::organisms::selectable_text::{self, TextSelection};
use loomfox_agents::catalog::AgentSpec;
use loomfox_core::channel::{self, Channel, NewChannel, Outcome, Post, Unmentioned};
use loomfox_core::fox::GOD;
use loomfox_host::summon::{self, Woken};

use crate::shell::Shell;
use crate::shell::atoms::arrive::{self, Entry};
use crate::shell::atoms::changes;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::attachments::{self, BoxKey, attach_into, file_words, is_image};
use crate::shell::molecules::chat::{self, CardTone};
use crate::shell::molecules::chat_scroll::{ChatScroll, Frame};
use crate::ui::motion;
use crate::shell::templates::companies::{Page, quiet};
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::data::{CompanyView, WorktreeRow};
use crate::tokens::icons::{ARROW_DOWN, CHEVRON_DOWN, SQUARE_CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::scroll_area::ScrollArea;
use crate::ui::textarea::Textarea;

/// A channel's posts as last read, and what told whether they changed.
pub(in crate::shell) struct ChannelData {
    pub name: String,
    pub posts: Vec<Post>,
    stamp: Option<(u64, SystemTime)>,
    /// What each finished task (in review or done) the posts name changed and cost, by short id.
    pub finished: std::collections::HashMap<String, Finished>,
    /// Each of the company's tasks when this was read (short id, status, last change): read
    /// again once any changes, so a card's started time, files and cost follow its task.
    tasks: Vec<(String, loomfox_core::task::TaskStatus, String)>,
    /// The tasks made from each bot answer, by the answer's post id ([`made_from_answers`]).
    pub made: std::collections::HashMap<String, Vec<String>>,
    /// The runs that worked here, by dispatch number: those that posted here and those a
    /// mention here woke, each with its bot. "session N" on a post is its run's place here.
    pub sessions: Vec<(u32, String)>,
    /// The files each post names that are there (in the channel's folder or its project's),
    /// by post id.
    pub files: std::collections::HashMap<String, Vec<std::path::PathBuf>>,
    /// When each task the posts name last moved to in progress (Unix seconds), by short id.
    pub started: std::collections::HashMap<String, u64>,
    /// What each bot post's action block asks for, checked against the company, by post id.
    pub acted: std::collections::HashMap<String, loomfox_core::chat_actions::Acted>,
    /// The channel's ledger of presses on those cards (in the app's state).
    pub ledger: loomfox_core::chat_actions::Ledger,
}

impl ChannelData {
    /// "session N": the place of `run` among the runs that worked here, from 1.
    pub fn session(&self, run: u32) -> Option<usize> {
        self.sessions.iter().position(|(n, _)| *n == run).map(|ix| ix + 1)
    }
}

/// What the channel says when your post couldn't be given at once to bots mid-run: those on
/// something else, or that can't be stopped (`later`), read it when their turn ends; those that
/// ask you something (`asks`) read it after your answer. None when there are none: a bot stopped
/// for your post shows as answering it.
pub(in crate::shell) fn busy_line(later: &[String], asks: &[String]) -> Option<String> {
    let line = |names: &[String], one: &str, many: &str| match names {
        [] => None,
        [name] => Some(t!(one, name = name).into_owned()),
        [rest @ .., last] => Some(t!(many, names = t!("common.and_list", rest = rest.join(", "), last = last)).into_owned()),
    };
    let lines: Vec<String> = [line(later, "ch.busy_one", "ch.busy_many"), line(asks, "ch.asks_one", "ch.asks_many")].into_iter().flatten().collect();
    (!lines.is_empty()).then(|| lines.join(" · "))
}

/// Under a note that @-mentioned bots (`names`): who got it, and where their answer comes. A
/// bot answers your note by mail to you, which lands in Needs you (not in its DM).
pub(in crate::shell) fn sent_line(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| t!("ch.sent_note", names = names.join(", ")).into_owned())
}

/// "3 bots invited · 3 sessions" in a channel's header: its members, and the runs that worked
/// here (left out while none). None with neither.
pub(in crate::shell) fn invited_line(members: usize, sessions: usize) -> Option<String> {
    let mut parts = Vec::new();
    if members > 0 {
        parts.push(crate::i18n::count(members, "ch.invited"));
    }
    if sessions > 0 {
        parts.push(crate::i18n::count(sessions, "ch.sessions"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The line under a task card's title: "Fern · started 12m ago". `started` is when the task
/// last moved to in progress.
pub(in crate::shell) fn card_line(who: String, started: Option<String>) -> String {
    let mut line = vec![who];
    line.extend(started.map(|ago| t!("ch.started", ago = ago).into_owned()));
    line.join(" · ")
}

/// When each of `named` (task short ids) last moved to in progress, from the company's activity
/// (newest first): Unix seconds, by id.
pub(in crate::shell) fn started_at(events: &[loomfox_core::activity::Event], named: &BTreeSet<String>) -> std::collections::HashMap<String, u64> {
    let mut out = std::collections::HashMap::new();
    for event in events.iter().filter(|event| event.verb == loomfox_core::activity::verb::STARTED) {
        let Some(id) = event.task.as_ref().filter(|id| named.contains(*id)) else { continue };
        if let Some(at) = loomfox_core::time::parse_rfc3339(&event.ts) {
            out.entry(id.clone()).or_insert(at);
        }
    }
    out
}

/// A finished task's work, as its card shows it: the files its branch changed and their lines
/// added and removed (None when that can't be known) and what its runs cost (None when no run
/// recorded a cost).
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct Finished {
    pub files: Option<usize>,
    pub lines: Option<(usize, usize)>,
    pub usd: Option<f64>,
}

/// A finished task's card line: "2 files changed · +14 −3 · $0.90", None when nothing is known.
pub(in crate::shell) fn finished_words(work: &Finished) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    if let Some(files) = work.files {
        words.push(crate::i18n::count(files, "ch.files"));
    }
    if let Some((added, removed)) = work.lines.filter(|(added, removed)| added + removed > 0) {
        words.push(format!("+{added} −{removed}"));
    }
    if let Some(usd) = work.usd {
        words.push(crate::shell::templates::companies::dollars(usd));
    }
    (!words.is_empty()).then(|| words.join(" · "))
}

/// The company's tasks in review or done: (short id, project folder, project id, key).
fn finished_tasks(company: &CompanyView) -> Vec<(String, std::path::PathBuf, String, String)> {
    use loomfox_core::task::TaskStatus;
    let mut out: Vec<(String, std::path::PathBuf, String, String)> = company
        .task_rows()
        .filter_map(|row| {
            let task = row.task.as_ref().filter(|task| matches!(task.status, TaskStatus::Review | TaskStatus::Done))?;
            let project = company.projects.get(row.project)?;
            Some((task.id.clone()?, project.path.clone(), project.id.clone(), task.key.clone()))
        })
        .collect();
    out.sort();
    out
}

/// Each of the company's tasks with a short id: (id, status, last change), sorted.
fn task_marks(company: &CompanyView) -> Vec<(String, loomfox_core::task::TaskStatus, String)> {
    let mut out: Vec<_> = company.task_rows().filter_map(|row| row.task.as_ref()).filter_map(|task| Some((task.id.clone()?, task.status, task.updated.clone()))).collect();
    out.sort_by(|a, b| (&a.0, &a.2).cmp(&(&b.0, &b.2)));
    out
}

/// The tasks made from bot answers among `posts`, by the answer's post id: each of Loomfox's
/// "Made OPN-7 from this answer" notes names its answer (`made_from`). A note from before it
/// did is for the newest bot answer above it in its thread.
pub(in crate::shell) fn made_from_answers(posts: &[Post]) -> std::collections::HashMap<String, Vec<String>> {
    let mut out: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for (ix, note) in posts.iter().enumerate() {
        let (Some(thread), true) = (note.thread.as_deref(), note.by == channel::LOOMFOX) else { continue };
        let ids = channel::task_ids(&note.text);
        let answer = match &note.made_from {
            Some(answer) => Some(answer.clone()),
            None if ids.iter().any(|id| made_from_answer_text(&note.text, id)) => posts[..ix]
                .iter()
                .rev()
                .find(|post| post.thread.as_deref() == Some(thread) && is_bot_answer(post))
                .map(|post| post.id.clone()),
            None => None,
        };
        if let Some(answer) = answer {
            let made = out.entry(answer).or_default();
            for id in ids {
                if !made.contains(&id) {
                    made.push(id);
                }
            }
        }
    }
    out
}

/// Whether `text` is Loomfox's "Made `id` from this answer" note, in any of the app's languages.
fn made_from_answer_text(text: &str, id: &str) -> bool {
    rust_i18n::available_locales!().iter().any(|locale| text == t!("ch.made_from_answer", id = id, locale = locale))
}

/// A post by a bot: not yours, Loomfox's, a skill's or an unverified one.
fn is_bot_answer(post: &Post) -> bool {
    post.by != GOD && post.by != channel::LOOMFOX && post.by != channel::UNVERIFIED && !post.by.starts_with(loomfox_core::notes_skill::BY)
}

/// The thread panel's left edge being dragged.
#[derive(Clone)]
struct DraggedThreadEdge;

impl Render for DraggedThreadEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A worker woken by your mention, until it answers in the thread or its run ends.
#[derive(Clone, Debug)]
pub(in crate::shell) struct Reading {
    pub channel: String,
    /// The mention's post: the worker reads its thread.
    pub post: String,
    pub thread: String,
    pub worker: String,
    pub n: u32,
    /// When its run started (Unix seconds), for "Thinking · 12s".
    pub since: u64,
    /// Its agent has begun its session (the session file has something in it): until then it
    /// is starting up.
    pub talking: bool,
    /// Its run's session id, once its record is read: its live line follows that session.
    pub session: Option<String>,
    /// When its turn was stopped for this post, which it was then given (Unix seconds): what it
    /// said before that answers an earlier post.
    pub given: Option<u64>,
}

/// Your post on its way, shown in the stream until it is in the channel: "Sending…", or
/// "Not sent · Retry" when it failed (the composer is cleared as it goes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Pending {
    /// Its own number: Retry and the answer from the send find it by this.
    pub id: u64,
    pub channel: String,
    pub thread: Option<String>,
    pub text: String,
    pub failed: bool,
    /// Typed while the post before it was being written: it goes once that one is.
    pub queued: bool,
    /// The company it was typed in: it is posted there or nowhere, whatever is shown by then.
    pub company: std::path::PathBuf,
}

/// What a post of yours wrote, back on the UI thread: its channel (or your notes), the post,
/// why anything failed, and who is left to reach.
struct Written {
    key: String,
    post: Post,
    failed: Vec<String>,
    wake: Option<Wake>,
}

/// Who a written post calls, reached after it is shown (see `Shell::wake_for_post`).
struct Wake {
    /// The globe folder it was posted in: a switch meanwhile changes nothing.
    globe: std::path::PathBuf,
    company: loomfox_core::Company,
    item: channel::Channel,
    post: Post,
    workers: Vec<String>,
    /// The bots with a run going, and that run: its mail has the post.
    busy: Vec<(String, u32)>,
    /// It answered questions to you: they are delivered.
    replied: bool,
}

/// A note's skill run, while it goes or after it failed (a finished one is in the notes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum SkillRun {
    Running,
    Failed(String),
}

/// New channel, while it is open.
pub(in crate::shell) struct NewChannelForm {
    pub name: Entity<TextInput>,
    pub purpose: Entity<TextInput>,
    pub goal: Option<u32>,
    pub project: Option<String>,
    pub members: BTreeSet<String>,
    pub goal_menu: bool,
    pub project_menu: bool,
    /// Who answers a post that @-mentions nobody.
    pub unmentioned: Unmentioned,
    /// Loomfox posts here when a task starts, goes to review or is done.
    pub task_updates: bool,
    pub error: Option<String>,
}

pub(in crate::shell) struct ChannelUi {
    pub data: Option<ChannelData>,
    pub loading: bool,
    /// The thread open at the side: its first post's id.
    pub thread: Option<String>,
    pub composer: Entity<TextInput>,
    pub reply: Entity<TextInput>,
    /// Files picked with + for the composer and for the thread's box, copied into the
    /// channel's folder and named in the post when it is sent.
    pub files: Vec<std::path::PathBuf>,
    pub reply_files: Vec<std::path::PathBuf>,
    /// The + menu that is open: the thread's box (true) or the composer.
    pub attach_menu: Option<bool>,
    /// An attached image open in the preview over the channel: the thread's box (true) or the
    /// composer, and its index among that box's files.
    pub preview: Option<(bool, usize)>,
    pub preview_focus: gpui::FocusHandle,
    pub reading: Vec<Reading>,
    pub sending: bool,
    /// Your posts on their way, oldest first: each until the channel has it, or failed.
    pub pending: Vec<Pending>,
    /// The last [`Pending::id`] given.
    pub pending_seq: u64,
    /// The hire proposal whose Details is open beside the stream, by approval number.
    pub proposal: Option<u32>,
    /// The command request whose card shows its whole call in place (its Details), by number.
    pub card_details: Option<u32>,
    /// A new task being drafted at the right of a DM, channel or your notes.
    pub task_draft: Option<crate::shell::organisms::chat_task_draft::TaskDraft>,
    /// The stream's scroll (your notes' too) and the thread's: they follow what arrives while
    /// you are at the bottom, and go down to your own posts.
    pub scroll: ChatScroll,
    pub thread_scroll: ChatScroll,
    /// The page last opened's unread key, and what you had read of it then (Unix seconds).
    pub opened: (String, u64),
    pub link_menu: bool,
    /// A picture a post shows, open large: the post's id and which of its pictures.
    pub viewing: Option<(String, usize)>,
    pub viewing_focus: gpui::FocusHandle,
    /// The note whose Send to a channel menu is open.
    pub send_menu: Option<usize>,
    /// Your own skills (name, description), read when your notes open.
    pub skills: Vec<(String, String)>,
    /// A note's skill run: going, or why it didn't finish. One goes at a time.
    pub skill_runs: std::collections::HashMap<String, SkillRun>,
    /// What the last post couldn't do (a mention that failed).
    pub notice: Option<String>,
    /// Loomfox's notes whose Try again is under way (by post id): another press waits for it.
    pub retrying: std::collections::HashSet<String>,
    /// What the last post did that isn't an answer yet: a bot it called is mid-run and reads it
    /// between steps. Whether it was posted in the thread, and the line.
    pub heads_up: Option<(bool, String)>,
    pub new: Option<NewChannelForm>,
    /// Make a channel for the task whose page is open.
    pub task_new: Option<crate::shell::organisms::task_channel::TaskChannelForm>,
    /// The archived channel whose Delete waits for your confirm, by name.
    pub delete_ask: Option<String>,
    /// The archived channel opened (read-only) on the Archived page, by name.
    pub archived_open: Option<String>,
    /// What is open at the right: the channel's details, its tasks or its files.
    pub panel: Option<ChannelPanel>,
    /// The @ picker's highlighted row (↑↓ move it).
    pub pick: usize,
    pub invite_menu: bool,
    pub more_menu: bool,
    /// Your notes show only what is pinned.
    pub pinned_only: bool,
    /// Your posts the channel doesn't have yet: sending, or not sent.
    /// A one-second tick redraws the live lines ("Thinking · 12s") while any shows.
    pub ticking: bool,
    /// Text selected in a message list (channel, thread, notes or a DM), for ⌘C.
    pub select: TextSelection,
    /// A run's trace rows you opened or folded, by row key: over what their state says.
    pub trace_open: std::collections::HashMap<String, bool>,
    /// The Copy menu open under an answer (its element name), if one is.
    pub copy_menu: Option<String>,
    /// Why a task thread's Restore or Undo didn't happen, by its row's key.
    pub restore_said: std::collections::HashMap<String, String>,
    /// Restore lines outside any task, for a channel's checkpoint rows (oldest first).
    pub restores: Vec<loomfox_core::activity::Event>,
}

impl ChannelUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        // Bare: the composer's card around them is the frame, as on the board.
        let composer = cx.new(|cx| Textarea::new(cx).bare().placeholder(t!("ch.ph_message").to_string()));
        let reply = cx.new(|cx| Textarea::new(cx).bare().placeholder(t!("ch.ph_reply").to_string()));
        // The @ picker follows what is typed.
        for input in [&composer, &reply] {
            cx.subscribe(input, |this: &mut Shell, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change(_)) {
                    this.ch.pick = 0;
                }
                cx.notify();
            })
            .detach();
        }
        Self {
            data: None,
            loading: false,
            thread: None,
            composer,
            reply,
            files: Vec::new(),
            reply_files: Vec::new(),
            attach_menu: None,
            preview: None,
            preview_focus: cx.focus_handle(),
            reading: Vec::new(),
            sending: false,
            pending: Vec::new(),
            pending_seq: 0,
            proposal: None,
            card_details: None,
            task_draft: None,
            scroll: ChatScroll::default(),
            thread_scroll: ChatScroll::default(),
            opened: (String::new(), 0),
            link_menu: false,
            viewing: None,
            viewing_focus: cx.focus_handle(),
            send_menu: None,
            skills: Vec::new(),
            skill_runs: std::collections::HashMap::new(),
            notice: None,
            retrying: std::collections::HashSet::new(),
            heads_up: None,
            new: None,
            task_new: None,
            delete_ask: None,
            archived_open: None,
            panel: None,
            pick: 0,
            invite_menu: false,
            select: TextSelection::new(),
            trace_open: std::collections::HashMap::new(),
            copy_menu: None,
            restore_said: std::collections::HashMap::new(),
            restores: Vec::new(),
            more_menu: false,
            pinned_only: false,
            ticking: false,
        }
    }
}

/// What the channel's right panel shows: everything (who is in it, its tasks, workflows and
/// files), or only its tasks or its files (the header's Tasks and Files buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum ChannelPanel {
    Details,
    Tasks,
    Files,
}

/// One row of the @ picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Pick {
    Bot { id: String, name: String },
    /// `@channel`: every member.
    Channel,
    /// Hire someone for this…: Hire a bot.
    Hire,
}

/// What the @ picker offers for the `word` typed after `@`: hired bots (id, name) whose id or
/// name starts with it, at most six; then, in a channel, `@channel` and Hire someone for this….
pub(in crate::shell) fn picks(bots: &[(&str, &str)], word: &str, notes: bool) -> Vec<Pick> {
    let word = word.to_lowercase();
    let mut out: Vec<Pick> = bots
        .iter()
        .filter(|(id, name)| id.to_lowercase().starts_with(&word) || name.to_lowercase().starts_with(&word))
        .take(6)
        .map(|(id, name)| Pick::Bot { id: id.to_string(), name: name.to_string() })
        .collect();
    if !notes {
        if "channel".starts_with(&word) {
            out.push(Pick::Channel);
        }
        out.push(Pick::Hire);
    }
    out
}

/// The company's task with short id `id` (`ALX-11`), with its project and bot.
/// Whether a task card in the channel (`owners`: each named task's card, by task id) is for
/// `run`'s task: that card shows the run's live line and Stop.
fn task_card_shows(company: &CompanyView, run: &crate::data::DispatchView, owners: &std::collections::HashMap<String, String>) -> bool {
    let Some(key) = run.task.as_deref() else { return false };
    company
        .task_rows()
        .filter(|row| company.projects.get(row.project).is_some_and(|project| project.id == run.project))
        .filter_map(|row| row.task.as_ref())
        .filter(|task| task.key == key)
        .filter_map(|task| task.id.as_deref())
        .any(|id| owners.contains_key(id))
}

fn task_row<'a>(company: &'a CompanyView, id: &str) -> Option<&'a WorktreeRow> {
    company.task_rows().find(|row| row.task.as_ref().and_then(|task| task.id.as_deref()) == Some(id))
}

/// The company's tasks that `posts` name, each once, first named first.
fn named_tasks<'a>(company: &'a CompanyView, posts: &[Post]) -> Vec<&'a WorktreeRow> {
    let mut ids: Vec<String> = Vec::new();
    for post in posts {
        for id in channel::task_ids(&post.text) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids.iter().filter_map(|id| task_row(company, id)).collect()
}

/// Where a task stands, as its badge on every Companies screen.
fn task_badge(company: &CompanyView, task: &crate::data::TaskRow, id: String, theme: &Theme, cx: &App) -> AnyElement {
    let state = crate::shell::organisms::home_work::row_state(company, task, loomfox_core::time::now_secs());
    crate::shell::molecules::task_state::state_badge(&state, id, theme, cx)
}

/// Which post shows each task's card in a view, by task id: the first post (in the order
/// shown) that names it, or that it was made from (`made`, [`made_from_answers`]). A later post
/// naming it again ("depends on ALX-11") shows no second card. Loomfox's notes draw no card, so
/// they own none.
pub(in crate::shell) fn card_owners<'a>(
    posts: impl IntoIterator<Item = &'a Post>,
    made: &std::collections::HashMap<String, Vec<String>>,
) -> std::collections::HashMap<String, String> {
    let mut owners = std::collections::HashMap::new();
    for post in posts.into_iter().filter(|post| post.by != channel::LOOMFOX) {
        for id in post_task_ids(post, made) {
            owners.entry(id).or_insert_with(|| post.id.clone());
        }
    }
    owners
}

/// The tasks `post` shows a card for if it owns them: those it names, then those made from it.
fn post_task_ids(post: &Post, made: &std::collections::HashMap<String, Vec<String>>) -> Vec<String> {
    let mut ids = channel::task_ids(&post.text);
    for id in made.get(&post.id).into_iter().flatten() {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

/// "─── Today ───" between days.
/// A small outlined chip, as the board draws a note's actions (Make a task, Pin, Send to…).
fn action_chip(id: impl Into<SharedString>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .gap_1()
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .text_color(theme.foreground)
        .hover(|this| this.bg(theme.accent))
}

/// The arrivals list of a channel's stream (see [`arrive`]).
fn stream_list(company: &std::path::Path, channel: &str) -> String {
    format!("ch-{}-{channel}", company.display())
}

/// The arrivals list of the thread under post `root` in a channel.
fn thread_list(company: &std::path::Path, channel: &str, root: &str) -> String {
    format!("ch-thread-{}-{channel}-{root}", company.display())
}

/// The lists `post` shows in: the stream (a thread's answers show under their post there too),
/// and its thread when it is in one.
fn arrival_lists(company: &std::path::Path, channel: &str, post: &Post) -> Vec<String> {
    let mut lists = vec![stream_list(company, channel)];
    lists.extend(post.thread.as_deref().map(|root| thread_list(company, channel, root)));
    lists
}

/// How a post comes in when it arrives: yours at once, anyone else's rising in.
fn arrival_of(post: &Post) -> Entry {
    if post.by == GOD { Entry::Quick } else { Entry::Rise }
}

fn day_divider(day: &str, theme: &Theme) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_3()
        .pt_2()
        .child(div().flex_1().h(px(1.0)).bg(theme.border))
        .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(capitalize(day)))
        .child(div().flex_1().h(px(1.0)).bg(theme.border))
        .into_any_element()
}


/// The `@word` being typed at the end of `text`: its byte offset (at the `@`) and the word.
pub(in crate::shell) fn trailing_mention(text: &str) -> Option<(usize, &str)> {
    let at = text.rfind('@')?;
    let word = &text[at + 1..];
    let starts = text[..at].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '.'));
    (starts && word.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')).then_some((at, word))
}

/// Where `text` @-mentions someone in `known` (ids and names, any case), `@you` or `@channel`:
/// the byte ranges to highlight, `@` included.
pub(in crate::shell) fn mention_ranges(text: &str, known: &[String]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut prev: Option<char> = None;
    let mut iter = text.char_indices().peekable();
    while let Some((at, c)) = iter.next() {
        if c == '@' && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '.')) {
            let start = at + 1;
            let mut end = start;
            while let Some(&(ix, next)) = iter.peek() {
                if next.is_alphanumeric() || next == '-' || next == '_' {
                    end = ix + next.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            let word = &text[start..end];
            let named = ["you", "channel", GOD].iter().any(|w| word.eq_ignore_ascii_case(w))
                || known.iter().any(|k| k.eq_ignore_ascii_case(word));
            if !word.is_empty() && named {
                ranges.push(at..end);
            }
            prev = text[..end].chars().next_back();
            continue;
        }
        prev = Some(c);
    }
    ranges
}

/// "2.4 MB", "830 KB", "512 bytes".
fn size_words(bytes: u64) -> String {
    match bytes {
        0..1_000 => t!("ch.bytes", n = bytes).into_owned(),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    }
}

/// What the preview says of an image beside its name: "2.4 MB · 3024 × 4032", with only what
/// its file tells.
fn image_facts(path: &std::path::Path) -> String {
    let mut facts = Vec::new();
    if let Ok(meta) = std::fs::metadata(path) {
        facts.push(size_words(meta.len()));
    }
    if let Ok(size) = imagesize::size(path) {
        facts.push(format!("{} × {}", size.width, size.height));
    }
    facts.join(" · ")
}

/// The box the preview fits a picture in (width, height): it shows whole, at most this big.
const PREVIEW_SIZE: (f32, f32) = (760.0, 560.0);

/// Your notes' key: no channel can be called this (names are letters, digits and dashes).
const NOTES: &str = ":notes";

/// A post someone else wrote: what counts as new to you (as `loomfox_core::unread` counts).
fn from_others(post: &Post) -> bool {
    post.by != GOD && post.by != channel::LOOMFOX
}

fn stamp(channel: &Channel) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(channel.messages_file()).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// "09:40" in local time.
fn clock(secs: u64) -> String {
    let local = (secs as i64 + crate::shell::organisms::home_work::local_offset(secs)).max(0) as u64;
    let (_, time) = loomfox_core::time::civil(local);
    time.get(..5).unwrap_or_default().to_string()
}

impl Shell {
    /// The channel `name`'s page.
    pub(in crate::shell) fn open_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.ch.data.as_ref().is_none_or(|data| data.name != name) {
            self.ch.data = None;
            self.ch.thread = None;
            self.ch.task_draft = None;
            self.ch.notice = None;
            self.ch.heads_up = None;
            // A project's channel opens with who is in it at the right.
            self.ch.panel = self
                .current_company()
                .and_then(|company| company.channels.iter().find(|item| item.name == name))
                .is_some_and(|item| item.project.is_some())
                .then_some(ChannelPanel::Details);
        }
        self.load_skills();
        self.go(Page::Channel(name.to_string()), cx);
        self.load_channel(cx);
    }

    /// Your own skills, for the `/` picker in your notes, in channels and in DMs.
    pub(in crate::shell) fn load_skills(&mut self) {
        if let Some(company) = self.current_company() {
            self.ch.skills = loomfox_core::notes_skill::yours(&company.globe)
                .into_iter()
                .map(|skill| (skill.name, skill.description.unwrap_or_default()))
                .collect();
        }
    }

    /// Your notes' page.
    pub(in crate::shell) fn open_notes(&mut self, cx: &mut Context<Self>) {
        if self.ch.data.as_ref().is_none_or(|data| data.name != NOTES) {
            self.ch.data = None;
            self.ch.thread = None;
            self.ch.task_draft = None;
            self.ch.notice = None;
            self.ch.heads_up = None;
        }
        self.load_skills();
        self.go(Page::Notes, cx);
        self.load_channel(cx);
    }

    /// What `ChannelData` is kept under for the page shown: a channel's name, or [`NOTES`].
    fn shown_key(&self) -> Option<String> {
        match &self.co.page {
            Page::Channel(name) => Some(name.clone()),
            Page::Notes => Some(NOTES.to_string()),
            _ => None,
        }
    }

    /// Reads the shown channel's posts off the UI thread, if they changed since last time.
    pub(in crate::shell) fn load_channel(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.shown_key() else { return };
        // What its checkpoint rows read: restores outside any task.
        self.ch.restores = self.current_company().map(|company| crate::shell::organisms::ai::task_chat::channel_restores(&company.path)).unwrap_or_default();
        let Some(company) = self.current_company() else { return };
        let channel = if key == NOTES {
            channel::notes(&company.path)
        } else {
            let Some(channel) = company.channels.iter().find(|channel| channel.name == key).cloned() else { return };
            channel
        };
        let company_path = company.path.clone();
        let now = stamp(&channel);
        let reading: Vec<Reading> = self.ch.reading.iter().filter(|item| item.channel == key).cloned().collect();
        let finished = finished_tasks(company);
        let tasks = task_marks(company);
        let foxes: Vec<String> = company.profiles.iter().map(|fox| fox.id.clone()).collect();
        // Where a file a post names is looked for: the channel's folder, then its project's.
        let mut places = vec![channel.dir.clone()];
        places.extend(
            channel.project.as_deref().and_then(|id| company.projects.iter().find(|project| project.id == id)).map(|project| project.path.clone()),
        );
        let same = self.ch.data.as_ref().is_some_and(|data| data.name == key && data.stamp == now && data.tasks == tasks);
        if (same && reading.is_empty()) || self.ch.loading {
            return;
        }
        self.ch.loading = true;
        let job = cx.background_executor().spawn(async move {
            // Screenshot runs hold the read back this many ms, to show the loading rows.
            #[cfg(feature = "screenshot")]
            if let Some(ms) = std::env::var("LOOMFOX_SCREENSHOT_LOAD_DELAY").ok().and_then(|ms| ms.parse().ok()) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let posts = channel::posts(&channel);
            // A woken worker stops "reading" once it posts in the thread after the mention, or
            // its run ends.
            let company = loomfox_core::Company::open(&company_path);
            // Each woken run's start, whether its agent has begun, and its session (its live line
            // follows that session once it is up).
            let started: Vec<(u32, u64, bool, String)> = reading
                .iter()
                .filter_map(|item| {
                    let run = loomfox_core::dispatch::get(company.as_ref()?, item.n)?;
                    let since = item.given.or_else(|| loomfox_core::time::parse_rfc3339(&run.started)).unwrap_or(item.since);
                    let talking = std::fs::metadata(&run.session_file).is_ok_and(|meta| meta.len() > 0);
                    Some((item.n, since, talking, run.session_id))
                })
                .collect();
            let done: Vec<(u32, String)> = reading
                .iter()
                .filter(|item| {
                    let answered = posts
                        .iter()
                        .skip_while(|post| post.id != item.post)
                        .skip(1)
                        .filter(|post| item.given.is_none_or(|given| loomfox_core::time::parse_rfc3339(&post.ts).is_none_or(|at| at >= given)))
                        // An unverified reply (a session host from before it kept bot posts)
                        // still ends the "working" it says it answers.
                        .any(|post| (post.by == item.worker || post.claimed_by.as_deref() == Some(item.worker.as_str())) && (post.thread.as_deref() == Some(item.thread.as_str()) || post.id == item.thread));
                    let ended = company
                        .as_ref()
                        .and_then(|company| loomfox_core::dispatch::get(company, item.n))
                        .is_none_or(|run| run.ended.is_some());
                    // A screenshot's stand-in (no post, no run) stays.
                    let stand_in = cfg!(feature = "screenshot") && item.post.is_empty();
                    (answered || ended) && !stand_in
                })
                .map(|item| (item.n, item.post.clone()))
                .collect();
            // Finished tasks the posts name: the files their branches changed and their runs' cost.
            let named: BTreeSet<String> = posts.iter().flat_map(|post| channel::task_ids(&post.text)).collect();
            let finished = finished
                .into_iter()
                .filter(|(id, ..)| named.contains(id))
                .map(|(id, path, project_id, key)| {
                    let project = loomfox_core::Project::open(path);
                    let diff = loomfox_core::task::get(&project, &foxes, &key)
                        .ok()
                        .filter(|task| task.base.is_some() && project.repo().is_some())
                        .and_then(|task| loomfox_core::task::diff(&project, &task).ok());
                    let files = diff.as_ref().map(Vec::len);
                    let lines = diff.as_ref().map(|files| {
                        files.iter().map(|file| crate::shell::pages::task_page::line_counts(&file.text)).fold((0, 0), |(a, r), (added, removed)| (a + added, r + removed))
                    });
                    let runs = loomfox_core::usage::task_runs(&company_path, &project_id, &key);
                    let usd = runs.iter().filter_map(|run| run.usd).reduce(|a, b| a + b);
                    (id, Finished { files, lines, usd })
                })
                .collect();
            // The runs that worked here: those that posted, and those a mention here woke.
            let mut sessions: Vec<(u32, String)> = posts.iter().filter_map(|post| post.run.map(|n| (n, post.by.clone()))).collect();
            if let Some(company) = &company {
                sessions.extend(
                    loomfox_core::dispatch::list(company)
                        .into_iter()
                        .filter(|run| run.channel.as_deref() == Some(key.as_str()))
                        .map(|run| (run.n, run.worker.unwrap_or_default())),
                );
            }
            sessions.sort();
            sessions.dedup_by_key(|(n, _)| *n);
            let files = posts
                .iter()
                .filter_map(|post| {
                    let found: Vec<std::path::PathBuf> = file_words(&post.text)
                        .into_iter()
                        .filter_map(|word| places.iter().map(|place| place.join(word)).find(|path| path.is_file()))
                        .collect();
                    (!found.is_empty()).then(|| (post.id.clone(), found))
                })
                .collect();
            let started_tasks = started_at(&loomfox_core::activity::recent(&company_path, usize::MAX), &named);
            let runs = started;
            let acted = posts
                .iter()
                .filter(|post| post.by != GOD)
                .filter_map(|post| Some((post.id.clone(), crate::shell::organisms::chat_actions::channel_acted(&company_path, &post.by, &loomfox_core::chat_actions::split(&post.text).1?))))
                .collect();
            let ledger = crate::shell::organisms::chat_actions::Place::channel(company_path.clone(), "", &key).ledger();
            let made = made_from_answers(&posts);
            (ChannelData { name: key, posts, stamp: now, finished, tasks, made, sessions, files, started: started_tasks, acted, ledger }, done, runs)
        });
        cx.spawn(async move |this, cx| {
            let (data, done, runs) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.ch.loading = false;
                this.ch.reading.retain(|item| !done.iter().any(|(n, post)| *n == item.n && *post == item.post));
                for item in &mut this.ch.reading {
                    if let Some((_, since, talking, session)) = runs.iter().find(|(n, ..)| *n == item.n) {
                        (item.since, item.talking, item.session) = (item.given.unwrap_or(*since), *talking, Some(session.clone()));
                    }
                }
                if this.shown_key().as_deref() == Some(data.name.as_str()) {
                    this.ch.data = Some(data);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Posts what is in the composer (or the thread's reply box) as you.
    fn send_channel_post(&mut self, in_thread: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = if in_thread { self.ch.reply.clone() } else { self.ch.composer.clone() };
        let Some(key) = self.shown_key() else { return };
        // Attached files go into the channel's folder and the post names them, so the page
        // shows them as file chips and bots can open them. The names land in the box first:
        // a post that fails keeps them there to send again.
        let files = std::mem::take(if in_thread { &mut self.ch.reply_files } else { &mut self.ch.files });
        if !files.is_empty() {
            let Some(company) = self.current_company() else { return };
            let dir = if key == NOTES {
                channel::notes(&company.path).dir
            } else {
                match company.channels.iter().find(|item| item.name == key) {
                    Some(item) => item.dir.clone(),
                    None => return,
                }
            };
            match attach_into(&dir, &files) {
                Ok(names) => {
                    let typed = input.read(cx).text().trim_end().to_string();
                    let gap = if typed.is_empty() { "" } else { "\n" };
                    let text = format!("{typed}{gap}{}", names.join(" "));
                    input.update(cx, |input, cx| input.set_text(text, window, cx));
                },
                Err(error) => {
                    *(if in_thread { &mut self.ch.reply_files } else { &mut self.ch.files }) = files;
                    self.ch.notice = Some(error);
                    cx.notify();
                    return;
                },
            }
        }
        let text = input.read(cx).text().trim().to_string();
        let thread = if in_thread { self.ch.thread.clone() } else { None };
        self.post_text(key, text, thread, Some(input), cx);
    }

    /// Takes the @ picker's `pick` for the word being typed in the composer (or the thread's box).
    fn apply_pick(&mut self, in_thread: bool, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let input = if in_thread { self.ch.reply.clone() } else { self.ch.composer.clone() };
        let text = input.read(cx).text().to_string();
        let Some((at, _)) = trailing_mention(&text) else { return };
        let head = text[..at].to_string();
        self.ch.pick = 0;
        let text = match pick {
            // The id: always what a mention resolves to, even for a two-word name.
            // The name when it is one word (mentions resolve names too), else the id: always
            // what a mention resolves to.
            Pick::Bot { name, .. } if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') => format!("{head}@{name} "),
            Pick::Bot { id, .. } => format!("{head}@{id} "),
            Pick::Channel => format!("{head}@channel "),
            Pick::Hire => {
                input.update(cx, |input, cx| input.set_text(head, window, cx));
                self.open_hire(None, window, cx);
                return;
            },
        };
        input.update(cx, |input, cx| input.set_text(text, window, cx));
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The composer's keys, as in a chat app: with the @ picker open ↑↓ move its highlight and
    /// ↵ or Tab take it; with the / list open ↵ or Tab complete the first skill; otherwise ↵
    /// sends and Shift-↵ (or ⌥↵) breaks the line. Esc leaves the box. While an IME is
    /// composing (Korean, Japanese…) every key is the IME's: ↵ there commits the syllable.
    fn composer_key(&mut self, in_thread: bool, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let input = if in_thread { self.ch.reply.clone() } else { self.ch.composer.clone() };
        let keys = &event.keystroke;
        let key = keys.key.as_str();
        let (composing, focused) = (input.read(cx).is_composing(), input.read(cx).is_focused(window));
        if composing {
            return;
        }
        // A picture on the clipboard (and no text, which the box pastes itself) attaches.
        if attachments::box_key(keys, composing, focused, keys.modifiers.secondary(cx)) == Some(BoxKey::PastePicture) && self.paste_picture(in_thread, cx) {
            cx.stop_propagation();
            return;
        }
        if attachments::box_key(keys, composing, focused, keys.modifiers.secondary(cx)) == Some(BoxKey::Attach) {
            cx.stop_propagation();
            self.channel_attach(in_thread, cx);
            return;
        }
        if key == "escape" {
            if focused {
                cx.stop_propagation();
                window.blur(cx);
            }
            return;
        }
        let text = input.read(cx).text().to_string();
        let plain = !keys.modifiers.modified();
        if let Some((_, word)) = trailing_mention(&text) {
            let notes = self.shown_key().as_deref() == Some(NOTES);
            let choices = match self.current_company() {
                Some(company) => {
                    let bots: Vec<(&str, &str)> =
                        company.profiles.iter().filter(|fox| !fox.pending).map(|fox| (fox.id.as_str(), fox.name.as_str())).collect();
                    picks(&bots, word, notes)
                },
                None => return,
            };
            let n = choices.len();
            if n > 0 && plain {
                let current = self.ch.pick.min(n - 1);
                match key {
                    "down" => self.ch.pick = (current + 1) % n,
                    "up" => self.ch.pick = (current + n - 1) % n,
                    "enter" | "tab" => {
                        cx.stop_propagation();
                        self.apply_pick(in_thread, choices[current].clone(), window, cx);
                        return;
                    },
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        // `/su` with the skills list open: ↵ or Tab take the first skill it shows.
        if plain && matches!(key, "enter" | "tab") && let Some(word) = text.strip_prefix('/').filter(|word| !word.contains(char::is_whitespace)) {
            let first = self.ch.skills.iter().map(|(name, _)| name).find(|name| name.starts_with(word)).cloned();
            if let Some(name) = first.filter(|name| name != word || key == "tab") {
                cx.stop_propagation();
                input.update(cx, |input, cx| input.set_text(format!("/{name} "), window, cx));
                return;
            }
        }
        // ↵ sends (⌘↵ too); Shift-↵ and ⌥↵ reach the box, which breaks the line.
        if crate::ui::input::sends_message(keys, false) {
            cx.stop_propagation();
            self.send_channel_post(in_thread, window, cx);
        }
    }

    /// Adds `paths` to the composer's files (or the thread's box), each once.
    fn add_attachments(&mut self, in_thread: bool, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        attachments::add_unique(if in_thread { &mut self.ch.reply_files } else { &mut self.ch.files }, paths);
        cx.notify();
    }

    /// ⌘V with a picture on the clipboard and no text: it attaches. Whether it did.
    fn paste_picture(&mut self, in_thread: bool, cx: &mut Context<Self>) -> bool {
        match attachments::clipboard_picture(cx) {
            None => false,
            Some(Ok(path)) => {
                self.add_attachments(in_thread, vec![path], cx);
                true
            },
            Some(Err(error)) => {
                self.ch.notice = Some(error);
                cx.notify();
                true
            },
        }
    }

    /// Takes file `ix` out of the composer (or the thread's box), and out of the preview.
    fn remove_attachment(&mut self, in_thread: bool, ix: usize, cx: &mut Context<Self>) {
        let files = if in_thread { &mut self.ch.reply_files } else { &mut self.ch.files };
        if ix < files.len() {
            files.remove(ix);
        }
        let left: Vec<usize> = files.iter().enumerate().filter(|(_, file)| is_image(file)).map(|(ix, _)| ix).collect();
        if let Some((box_thread, open)) = self.ch.preview
            && box_thread == in_thread
        {
            // The next picture, else the one before, else none left to show.
            self.ch.preview = left.iter().find(|n| **n >= open.min(ix)).or(left.last()).map(|n| (in_thread, *n));
        }
        cx.notify();
    }

    fn open_preview(&mut self, in_thread: bool, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.ch.preview = Some((in_thread, ix));
        window.focus(&self.ch.preview_focus, cx);
        cx.notify();
    }

    /// The preview's next (or previous) picture, round the end.
    fn step_preview(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some((in_thread, open)) = self.ch.preview else { return };
        let files = if in_thread { &self.ch.reply_files } else { &self.ch.files };
        let shown: Vec<usize> = files.iter().enumerate().filter(|(_, file)| is_image(file)).map(|(ix, _)| ix).collect();
        let Some(at) = shown.iter().position(|ix| *ix == open) else { return };
        let next = if forward { (at + 1) % shown.len() } else { (at + shown.len() - 1) % shown.len() };
        self.ch.preview = Some((in_thread, shown[next]));
        cx.notify();
    }

    /// Replace in the preview: pick another file in its place.
    fn replace_attachment(&mut self, in_thread: bool, ix: usize, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            if let Some(path) = std::env::split_paths(&paths).find(|path| !path.as_os_str().is_empty()) {
                self.put_attachment(in_thread, ix, path, cx);
            }
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(t!("ch.replace").into_owned().into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.put_attachment(in_thread, ix, path, cx));
        })
        .detach();
    }

    fn put_attachment(&mut self, in_thread: bool, ix: usize, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let files = if in_thread { &mut self.ch.reply_files } else { &mut self.ch.files };
        if ix < files.len() && !files.contains(&path) {
            files[ix] = path;
            // Replaced by something that isn't a picture: nothing left here to preview.
            if !is_image(&files[ix]) {
                self.ch.preview = None;
            }
        }
        cx.notify();
    }

    /// The attached picture open over the channel (the attach-preview board): its name, which
    /// of the box's pictures it is with its size, Replace, Remove and Close (Esc); the picture
    /// with ‹ › (← →); the box's pictures below to pick another.
    fn attach_preview(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (in_thread, open) = self.ch.preview?;
        let files = if in_thread { &self.ch.reply_files } else { &self.ch.files };
        let file = files.get(open).filter(|file| is_image(file))?.clone();
        let shown: Vec<usize> = files.iter().enumerate().filter(|(_, file)| is_image(file)).map(|(ix, _)| ix).collect();
        let at = shown.iter().position(|ix| *ix == open)? + 1;
        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let facts = image_facts(&file);
        let line = if facts.is_empty() { t!("ch.of", at = at, total = shown.len()).into_owned() } else { t!("ch.of_facts", at = at, total = shown.len(), facts = facts).into_owned() };
        let button = |id: &'static str, label: String| Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Sm).rounded_full();
        let nav = |id: &'static str, glyph: &'static str, forward: bool| {
            probed(
                id,
                div()
                    .id(id)
                    .flex_none()
                    .size(px(40.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .text_lg()
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(glyph)
                    .on_click(cx.listener(move |this, _, _, cx| this.step_preview(forward, cx))),
            )
        };
        let many = shown.len() > 1;
        let strip: Vec<AnyElement> = shown
            .iter()
            .map(|ix| {
                let ix = *ix;
                let on = ix == open;
                probed(
                    format!("ch-preview-pick-{ix}"),
                    div()
                        .id(("ch-preview-pick", ix))
                        .size(px(56.0))
                        .rounded(px(8.0))
                        .border_2()
                        .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                        .when(!on, |this| this.opacity(0.55))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ch.preview = Some((in_thread, ix));
                            cx.notify();
                        }))
                        .child(div().size(px(52.0)).rounded(px(6.0)).overflow_hidden().child(img(files[ix].clone()).size(px(52.0)).object_fit(gpui::ObjectFit::Cover))),
                )
            })
            .collect();
        Some(
            div()
                .id("ch-preview")
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&self.ch.preview_focus)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                    "escape" => {
                        this.ch.preview = None;
                        cx.notify();
                    },
                    "left" => this.step_preview(false, cx),
                    "right" => this.step_preview(true, cx),
                    _ => {},
                }))
                .bg(theme.background)
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_5()
                        .py_3p5()
                        .text_sm()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(div().text_color(theme.muted_foreground).child(line))
                        .child(div().flex_1())
                        .child(probed("ch-preview-replace", button("ch-preview-replace", t!("ch.replace").to_string()).on_click(cx.listener(move |this, _, _, cx| this.replace_attachment(in_thread, open, cx)))))
                        .child(probed(
                            "ch-preview-remove",
                            div()
                                .id("ch-preview-remove")
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .border_1()
                                .border_color(brand::failed().opacity(0.5))
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(brand::failed())
                                .cursor_pointer()
                                .hover(|this| this.bg(brand::failed().opacity(0.12)))
                                .child(t!("ch.remove").to_string())
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_attachment(in_thread, open, cx))),
                        ))
                        .child(probed(
                            "ch-preview-close",
                            button("ch-preview-close", t!("ch.close_esc").to_string()).on_click(cx.listener(|this, _, _, cx| {
                                this.ch.preview = None;
                                cx.notify();
                            })),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_6()
                        .px_6()
                        .when(many, |this| this.child(nav("ch-preview-prev", "‹", false)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .overflow_hidden()
                                .child(img(file).w(px(PREVIEW_SIZE.0)).h(px(PREVIEW_SIZE.1)).object_fit(gpui::ObjectFit::Contain)),
                        )
                        .when(many, |this| this.child(nav("ch-preview-next", "›", true))),
                )
                .child(div().flex().justify_center().gap_2().p_3p5().children(strip))
                .into_any_element(),
        )
    }

    /// + in the composer: pick files to send with the post.
    fn channel_attach(&mut self, in_thread: bool, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            let picked: Vec<std::path::PathBuf> = std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty()).collect();
            let files = if in_thread { &mut self.ch.reply_files } else { &mut self.ch.files };
            for path in picked {
                if !files.contains(&path) {
                    files.push(path);
                }
            }
            cx.notify();
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(t!("ch.attach").into_owned().into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| {
                let files = if in_thread { &mut this.ch.reply_files } else { &mut this.ch.files };
                for path in paths {
                    if !files.contains(&path) {
                        files.push(path);
                    }
                }
                let input = if in_thread { this.ch.reply.clone() } else { this.ch.composer.clone() };
                cx.notify();
                // Back to the box, ready to write.
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, cx| {
                        let handle = input.focus_handle(cx);
                        window.focus(&handle, cx);
                    });
                }
            });
        })
        .detach();
    }

    /// Adds `worker` to the shown channel's members.
    fn invite_bot(&mut self, worker: &str, cx: &mut Context<Self>) {
        let Some(name) = self.shown_key() else { return };
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let result = loomfox_core::Company::open(&path)
            .ok_or_else(|| t!("ch.folder_gone").to_string())
            .and_then(|company| {
                let item = channel::get(&path, &name).ok_or_else(|| t!("ch.channel_gone", name = name).into_owned())?;
                channel::invite(&company, &item, worker)
            });
        self.ch.invite_menu = false;
        self.ch.notice = result.err();
        self.reload(cx);
        cx.notify();
    }

    /// `/name …` sent from a DM: a skill of yours runs in your notes, as from a channel (its
    /// answer is kept there, never sent to the bot); else a command of the bot's agent (`/mcp`)
    /// is typed into the bot's session, whose terminal opens; any other `/name` is refused.
    /// False when `text` is an ordinary message.
    pub(in crate::shell) fn send_slash_from(&mut self, text: &str, clear: Entity<TextInput>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let agent = self.dm_agent();
        match dm_slash(text, &self.ch.skills, agent.as_ref().map(|(name, caps)| (name.as_str(), *caps))) {
            None => false,
            Some(Slash::Refused(refused)) => {
                self.ch.notice = Some(refused);
                cx.notify();
                true
            },
            Some(Slash::Skill(_)) => {
                self.post_text(NOTES.to_string(), text.trim().to_string(), None, Some(clear), cx);
                true
            },
            Some(Slash::Agent(_)) => {
                self.direct_agent_command(text.trim().to_string(), false, window, cx);
                true
            },
        }
    }

    /// Posts `text` as you to the channel `key` (or your notes), in `thread` if given. Mentions
    /// go out, and a worker with no run going is woken, all off the UI thread. `clear` is the
    /// box it came from, emptied once it is posted; posting from your notes opens the channel.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn post_text(
        &mut self,
        key: String,
        text: String,
        thread: Option<String>,
        clear: Option<Entity<TextInput>>,
        cx: &mut Context<Self>,
    ) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        self.post_text_in(company, key, text, thread, clear, cx);
    }

    /// [`Self::post_text`] in the company whose folder is `company_path`, shown or not. A
    /// company no longer there gets nothing: the post is marked not sent.
    fn post_text_in(
        &mut self,
        company_path: std::path::PathBuf,
        key: String,
        text: String,
        thread: Option<String>,
        clear: Option<Entity<TextInput>>,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            return;
        }
        // A note naming one of your skills runs it; one run at a time. Typed in a channel, it
        // runs in your notes too, where its answer is kept: it is never posted to the channel.
        let skill = loomfox_core::notes_skill::parse(&text).map(|(name, _)| name.to_string());
        let known = skill.as_ref().is_some_and(|name| self.ch.skills.iter().any(|(skill, _)| skill == name));
        if key != NOTES && clear.is_some() && let Some(Err(refused)) = slash_command(&text, &self.ch.skills) {
            self.ch.notice = Some(refused);
            cx.notify();
            return;
        }
        let skill = skill.filter(|_| key == NOTES || clear.is_some());
        let key = if skill.is_some() { NOTES.to_string() } else { key };
        let thread = if skill.is_some() { None } else { thread };
        if known && self.ch.skill_runs.values().any(|run| *run == SkillRun::Running) {
            self.ch.notice = Some(t!("ch.one_skill").to_string());
            cx.notify();
            return;
        }
        // Typed while your post before it is being written: shown at once, sent after it.
        if self.ch.sending {
            if skill.is_none() && key != NOTES && let Some(input) = &clear {
                self.ch.pending_seq += 1;
                let in_thread = thread.is_some();
                self.ch.pending.push(Pending { id: self.ch.pending_seq, channel: key, thread, text, failed: false, queued: true, company: company_path });
                input.update(cx, |input, cx| input.prefill("", cx));
                if in_thread { &self.ch.thread_scroll } else { &self.ch.scroll }.yours();
                cx.notify();
            }
            return;
        }
        let here = self.current_company().is_some_and(|company| company.path == company_path);
        let Some(company) = self.companies.iter().find(|company| company.path == company_path) else {
            if skill.is_none() && key != NOTES && clear.is_some() {
                self.ch.pending_seq += 1;
                self.ch.pending.push(Pending { id: self.ch.pending_seq, channel: key, thread, text, failed: true, queued: false, company: company_path });
                self.ch.notice = Some(t!("ch.folder_gone").to_string());
                cx.notify();
            }
            return;
        };
        let globe = company.globe.clone();
        // Your reply in a thread answers the questions to you waiting there (see `ask_box`).
        let asked: Vec<String> = match (&thread, company.channels.iter().find(|item| item.name == key)) {
            (Some(root), Some(item)) => self
                .ch
                .data
                .as_ref()
                .filter(|data| here && data.name == key)
                .map(|data| {
                    data.posts
                        .iter()
                        .filter(|post| post.id == *root || post.thread.as_deref() == Some(root.as_str()))
                        .filter_map(|post| channel::asked_mail(&company.home.mail, item, post).map(|mail| mail.id.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        self.ch.sending = true;
        self.ch.notice = None;
        self.ch.heads_up = None;
        let in_thread = thread.is_some();
        // A post you typed shows in the stream as it goes, and the box is free for the next.
        let shown = skill.is_none() && key != NOTES && clear.is_some();
        self.ch.pending_seq += 1;
        let mine = self.ch.pending_seq;
        if shown {
            self.ch.pending.push(Pending { id: mine, channel: key.clone(), thread: thread.clone(), text: text.clone(), failed: false, queued: false, company: company_path.clone() });
        }
        if shown && let Some(input) = &clear {
            input.update(cx, |input, cx| input.prefill("", cx));
            if in_thread { &self.ch.thread_scroll } else { &self.ch.scroll }.yours();
        }
        // Drawn now, with this frame: never after the writing below.
        cx.notify();
        // First the post is written (quick); the bots it calls are woken after, apart, so the
        // post is in the channel, and the box sends again, while they start (seconds).
        let open_path = company_path.clone();
        let job = cx.background_executor().spawn(async move {
            let company_path = open_path;
            let company = loomfox_core::Company::open(&company_path).ok_or_else(|| t!("ch.folder_gone").to_string())?;
            let live = crate::shell::live_session_files();
            if key == NOTES {
                let posted = channel::note_to_self(&company, &text, &live)?;
                let failed = posted
                    .calls
                    .into_iter()
                    .filter_map(|call| match call.outcome {
                        Outcome::Failed(error) => Some(error),
                        _ => None,
                    })
                    .collect();
                return Ok::<_, String>(Written { key, post: posted.post, failed, wake: None });
            }
            let item = channel::get(&company_path, &key).ok_or_else(|| t!("ch.channel_gone", name = key).into_owned())?;
            // Written as from the phone ([`crate::host::actions::write_post`]): your mention of a
            // bot mid-run went to that run's mail (`busy`).
            let env = crate::host::AppEnv { no_host: t!("ch.no_host").to_string() };
            let written = crate::host::actions::write_post(&env, &company, &item, &text, thread.as_deref(), &asked)?;
            let wake = (written.replied || !written.wake.is_empty() || !written.busy.is_empty())
                .then(|| Wake { globe, company, item, post: written.post.clone(), workers: written.wake, busy: written.busy, replied: written.replied });
            Ok(Written { key, post: written.post, failed: written.failed, wake })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Written { key, post, failed, wake }) => {
                        this.ch.pending.retain(|pending| pending.id != mine);
                        // In the stream as the pending row goes, in the same frame, and still
                        // (it was there already): the read below brings the rest.
                        let shown_here = this.current_company().is_some_and(|company| company.path == company_path);
                        if shown_here && this.ch.data.as_ref().is_some_and(|data| data.name == key) {
                            for list in arrival_lists(&company_path, &key, &post) {
                                arrive::settle(&list, &post.id);
                            }
                            if let Some(data) = this.ch.data.as_mut().filter(|data| !data.posts.iter().any(|each| each.id == post.id)) {
                                data.posts.push(post.clone());
                            }
                        }
                        if clear.is_some() {
                            crate::platform::play_sent_sound();
                        }
                        let mut notice = (!failed.is_empty()).then(|| failed.join(" "));
                        match (&skill, known) {
                            (Some(_), true) => {
                                this.run_note_skill(post.clone(), cx);
                                notice = this.ch.notice.take().or(notice);
                            },
                            (Some(name), false) => notice = Some(t!("ch.no_skill", name = name).into_owned()),
                            _ => {},
                        }
                        // Sent on from your notes, or a skill run from a channel: you see it where
                        // it went.
                        if clear.is_none() && key != NOTES && this.shown_key().as_deref() == Some(NOTES) {
                            this.open_channel(&key, cx);
                        } else if key == NOTES && this.shown_key().as_deref() != Some(NOTES) {
                            this.open_notes(cx);
                        }
                        this.ch.notice = notice;
                        // Posts typed meanwhile wait for the bots to be woken, so each wake sees
                        // the runs the one before started (and none starts twice).
                        match wake {
                            Some(wake) => this.wake_for_post(key, in_thread, wake, cx),
                            None => this.ch.sending = false,
                        }
                    },
                    Err(error) => {
                        this.ch.sending = false;
                        // Those typed after it are not sent ahead of it: each can be retried.
                        for queued in this.ch.pending.iter_mut().filter(|pending| pending.queued) {
                            queued.queued = false;
                            queued.failed = true;
                        }
                        if let Some(pending) = this.ch.pending.iter_mut().find(|pending| pending.id == mine) {
                            pending.failed = true;
                            // Back in view, should the stream have grown since.
                            if in_thread { &this.ch.thread_scroll } else { &this.ch.scroll }.yours();
                        }
                        this.ch.notice = Some(error);
                    },
                }
                this.load_channel(cx);
                this.send_queued(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The bots a post of yours called (`wake`), reached off the UI thread once it is written: one
    /// already answering that thread is stopped and answers this post instead
    /// ([`crate::host::actions::answer_busy`]), the others are woken, and the questions to you it
    /// answered are delivered. Who has it shows as reading it.
    fn wake_for_post(&mut self, key: String, in_thread: bool, wake: Wake, cx: &mut Context<Self>) {
        let job = cx.background_executor().spawn(async move {
            let Wake { globe, company, item, post, workers, busy, replied } = wake;
            let reached = crate::host::actions::answer_busy(crate::host::dir().as_deref(), &company, &item, &post, &busy);
            // Those that can't be woken get the post as mail, and one note in the thread says
            // why for all of them (once, should each fail the same way), under the post.
            let env = crate::host::AppEnv { no_host: t!("ch.no_host").to_string() };
            let woke = crate::host::actions::wake_post(&env, &globe, &company, &item, &post, &workers, replied);
            (post, reached, woke.started)
        });
        cx.spawn(async move |this, cx| {
            let (post, reached, woke) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.ch.sending = false;
                let thread = post.thread.clone().unwrap_or_else(|| post.id.clone());
                let now = loomfox_core::time::now_secs();
                let (mut later, mut asks) = (Vec::new(), Vec::new());
                let mut has_it: Vec<(String, u32, Option<u64>)> = woke.into_iter().map(|(worker, n)| (worker, n, None)).collect();
                for (worker, n, delivery) in reached {
                    use crate::host::wake::{Delivery, waits_on_you};
                    let name = this.current_company().map_or_else(|| worker.clone(), |company| company.fox_name(&worker));
                    match delivery {
                        Delivery::Typed(_) => has_it.push((worker, n, Some(now))),
                        Delivery::Waiting(_, why) if waits_on_you(&why) => asks.push(name),
                        Delivery::Waiting(..) => later.push(name),
                        // Its own turn's end took the post up meanwhile.
                        Delivery::Nothing => has_it.push((worker, n, Some(now))),
                    }
                }
                this.ch.heads_up = busy_line(&later, &asks).map(|line| (in_thread, line));
                for (worker, n, given) in has_it {
                    // One row per bot and run: the newer post's, its time from now.
                    this.ch.reading.retain(|item| item.n != n || item.worker != worker);
                    this.ch.reading.push(Reading {
                        channel: key.clone(),
                        post: post.id.clone(),
                        thread: thread.clone(),
                        worker,
                        n,
                        since: now,
                        talking: given.is_some(),
                        session: None,
                        given,
                    });
                    if in_thread { &this.ch.thread_scroll } else { &this.ch.scroll }.yours();
                }
                this.tick_while_live(cx);
                // Why some couldn't be woken is Loomfox's note under the post (kept, with Try
                // again), not a line under the box.
                this.load_channel(cx);
                this.send_queued(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Your next post typed while one was being written goes now, in its place in the stream.
    fn send_queued(&mut self, cx: &mut Context<Self>) {
        if self.ch.sending {
            return;
        }
        let Some(ix) = self.ch.pending.iter().position(|pending| pending.queued) else { return };
        let pending = self.ch.pending.remove(ix);
        let input = if pending.thread.is_some() { self.ch.reply.clone() } else { self.ch.composer.clone() };
        let draft = input.read(cx).text();
        let before = self.ch.pending.len();
        self.post_text_in(pending.company, pending.channel, pending.text, pending.thread, Some(input.clone()), cx);
        if self.ch.pending.len() > before
            && let Some(sent) = self.ch.pending.pop()
        {
            self.ch.pending.insert(ix, sent);
        }
        if !draft.is_empty() {
            input.update(cx, |input, cx| input.prefill(&draft, cx));
        }
    }

    /// You pressed Allow on Loomfox's note asking your OK for bots to work in this channel's own
    /// folder: they may from now on ([`loomfox_core::folder_trust::grant`]), and they wake for the
    /// post they were called for, as if it had just been sent.
    fn allow_bots(&mut self, note: Post, cx: &mut Context<Self>) {
        let (Some(company), Some(key)) = (self.current_company(), self.shown_key()) else { return };
        let (company_path, globe) = (company.path.clone(), company.globe.clone());
        let job = cx.background_executor().spawn(async move {
            let company = loomfox_core::Company::open(&company_path).ok_or_else(|| t!("ch.folder_gone").to_string())?;
            let item = channel::get(&company_path, &key).ok_or_else(|| t!("ch.channel_gone", name = key).into_owned())?;
            let host = || crate::host::shared().ok_or_else(|| t!("ch.no_host").to_string());
            let claude_json = loomfox_core::folder_trust::user_claude_json().ok_or_else(|| t!("ch.no_home").to_string())?;
            let answered = summon::allow(host, &globe, &company, &item, &note, &claude_json)?;
            let woke: Vec<(String, u32)> = answered
                .each
                .into_iter()
                .filter_map(|(worker, woken)| match woken {
                    Woken::Started(n) => Some((worker, n)),
                    Woken::Waiting(_) => None,
                })
                .collect();
            Ok::<_, String>((key, note, woke))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((key, note, woke)) => {
                        let (post, thread) = match &note.needs_ok {
                            Some(ask) => (ask.post.clone(), note.thread.clone().unwrap_or_else(|| ask.post.clone())),
                            None => (note.id.clone(), note.id.clone()),
                        };
                        for (worker, n) in woke {
                            this.ch.reading.push(Reading {
                                channel: key.clone(),
                                post: post.clone(),
                                thread: thread.clone(),
                                worker,
                                n,
                                since: loomfox_core::time::now_secs(),
                                talking: false,
                                session: None,
                                given: None,
                            });
                        }
                        this.tick_while_live(cx);
                        // Those still not woken: Loomfox's note under the post says why.
                        this.ch.notice = None;
                    },
                    Err(error) => this.ch.notice = Some(error),
                }
                this.reload(cx);
                this.load_channel(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// You pressed Try again on Loomfox's note that bots couldn't be woken for a post: those
    /// whose agent didn't start are woken for it again ([`summon::retry`]); should they still not
    /// start, a new note says why.
    fn retry_bots(&mut self, note: Post, cx: &mut Context<Self>) {
        let (Some(company), Some(key)) = (self.current_company(), self.shown_key()) else { return };
        let (company_path, globe, note_id) = (company.path.clone(), company.globe.clone(), note.id.clone());
        if !self.ch.retrying.insert(note_id.clone()) {
            return;
        }
        let job = cx.background_executor().spawn(async move {
            let company = loomfox_core::Company::open(&company_path).ok_or_else(|| t!("ch.folder_gone").to_string())?;
            let item = channel::get(&company_path, &key).ok_or_else(|| t!("ch.channel_gone", name = key).into_owned())?;
            let host = || crate::host::shared().ok_or_else(|| t!("ch.no_host").to_string());
            let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
            let answered = summon::retry(host, &globe, &company, &item, &note, &claude_json)?;
            let woke: Vec<(String, u32)> = answered
                .each
                .into_iter()
                .filter_map(|(worker, woken)| match woken {
                    Woken::Started(n) => Some((worker, n)),
                    Woken::Waiting(_) => None,
                })
                .collect();
            Ok::<_, String>((key, note, woke))
        });
        cx.spawn(async move |this, cx| {
            let (result, id) = (job.await, note_id);
            let _ = this.update(cx, |this, cx| {
                this.ch.retrying.remove(&id);
                match result {
                    Ok((key, note, woke)) => {
                        let post = note.not_woken.as_ref().map_or_else(|| note.id.clone(), |ask| ask.post.clone());
                        let thread = note.thread.clone().unwrap_or_else(|| post.clone());
                        for (worker, n) in woke {
                            this.ch.reading.retain(|item| item.n != n || item.worker != worker);
                            this.ch.reading.push(Reading {
                                channel: key.clone(),
                                post: post.clone(),
                                thread: thread.clone(),
                                worker,
                                n,
                                since: loomfox_core::time::now_secs(),
                                talking: false,
                                session: None,
                                given: None,
                            });
                        }
                        this.tick_while_live(cx);
                    },
                    Err(error) => this.ch.notice = Some(error),
                }
                this.load_channel(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Redraws every second while a live line shows how long ("Thinking · 12s"): a woken bot in
    /// a channel, or a DM's answer on its way. Stops by itself once none shows.
    pub(in crate::shell) fn tick_while_live(&mut self, cx: &mut Context<Self>) {
        if self.ch.ticking || (self.ch.reading.is_empty() && self.direct.busy.is_none()) {
            return;
        }
        self.ch.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let going = this.update(cx, |this, cx| {
                    let going = !this.ch.reading.is_empty() || this.direct.busy.is_some();
                    this.ch.ticking = going;
                    if going {
                        cx.notify();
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

    /// Links the shown channel to `project`, or unlinks it.
    fn link_channel(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        let Page::Channel(name) = &self.co.page else { return };
        let Some(company) = self.current_company() else { return };
        let result = loomfox_core::Company::open(&company.path)
            .ok_or_else(|| t!("ch.folder_gone").to_string())
            .and_then(|view| {
                let item = channel::get(&company.path, name).ok_or_else(|| t!("ch.channel_gone", name = name).into_owned())?;
                channel::set_project(&view, &item, project.as_deref())
            });
        self.ch.link_menu = false;
        self.ch.notice = result.err();
        self.reload(cx);
        cx.notify();
    }

    /// The sidebar's channel rows.
    pub(in crate::shell) fn channel_rows(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let page = self.co.page.clone();
        company
            .channels
            .iter()
            .enumerate()
            .map(|(ix, item)| {
                let selected = matches!(&page, Page::Channel(name) if *name == item.name);
                let name = item.name.clone();
                let unread = self.unread(company, &loomfox_core::unread::channel_key(&item.name));
                probed(
                    format!("co-channel-{}", item.name),
                    div()
                        .id(("co-channel", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .truncate()
                        .when(selected, |this| this.bg(theme.accent).text_color(theme.accent_foreground))
                        .when(!selected, |this| this.text_color(theme.muted_foreground))
                        .hover(|this| this.bg(theme.accent).text_color(theme.foreground))
                        .child(div().flex_1().min_w_0().truncate().when(unread > 0, |this| this.text_color(theme.foreground)).child(format!("# {}", item.name)))
                        .children(crate::shell::templates::companies::unread_badge(unread, format!("co-unread-ch-{}", item.name), cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_channel(&name, cx))),
                )
            })
            .collect()
    }

    /// New channel's "+" by the Channels heading.
    pub(in crate::shell) fn new_channel_button(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            "co-channel-new",
            div()
                .id("co-channel-new")
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(theme.muted_foreground)
                .hover(|this| this.text_color(theme.foreground).bg(theme.accent))
                .child("+")
                .on_click(cx.listener(|this, _, _, cx| this.open_new_channel(cx))),
        )
    }

    /// The "+ New channel" row under the channels.
    pub(in crate::shell) fn new_channel_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            "co-channel-new-row",
            div()
                .id("co-channel-new-row")
                .w_full()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .text_color(theme.muted_foreground)
                .hover(|this| this.bg(theme.accent).text_color(theme.foreground))
                .child(t!("co.new_channel_row"))
                .on_click(cx.listener(|this, _, _, cx| this.open_new_channel(cx))),
        )
    }

    /// The "+" by the Projects heading, which opens the add-project menu.
    pub(in crate::shell) fn add_project_button(&self, theme: &Theme) -> AnyElement {
        probed(
            "co-project-add",
            div()
                .id("co-project-add")
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(theme.muted_foreground)
                .hover(|this| this.text_color(theme.foreground).bg(theme.accent))
                .child("+"),
        )
    }

    pub(in crate::shell) fn open_new_channel(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let members = company.profiles.iter().filter(|fox| !fox.pending).map(|fox| fox.id.clone()).collect();
        let goal = company.home.goals.iter().map(|goal| goal.n).min();
        self.ch.new = Some(NewChannelForm {
            name: cx.new(|cx| TextInput::new(cx).placeholder("gift-cards")),
            purpose: cx.new(|cx| TextInput::new(cx).placeholder(t!("ch.ph_purpose").to_string())),
            goal,
            project: None,
            members,
            goal_menu: false,
            project_menu: false,
            unmentioned: Unmentioned::Everyone,
            task_updates: false,
            error: None,
        });
        cx.notify();
    }

    fn create_channel(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let Some(form) = &self.ch.new else { return };
        let new = NewChannel {
            name: form.name.read(cx).text().to_string(),
            purpose: form.purpose.read(cx).text().to_string(),
            goal: form.goal,
            project: form.project.clone(),
            members: form.members.iter().cloned().collect(),
            unmentioned: form.unmentioned,
            task_updates: form.task_updates,
            task: None,
        };
        match channel::create(&path, &new) {
            Ok(made) => {
                // Bots you let work in the company's channel folders may work in this one too.
                if let (Some(company), Some(claude_json)) = (loomfox_core::Company::open(&path), loomfox_core::folder_trust::user_claude_json())
                    && let Err(error) = loomfox_core::folder_trust::channel_created(&company, &made, &claude_json)
                {
                    eprintln!("loomfox: {error}");
                }
                self.ch.new = None;
                // Opened now (its page reads its own file); its Details side follows the read.
                self.open_channel(&made.name, cx);
                let name = made.name.clone();
                self.reload_then(cx, move |this, _, cx| {
                    if this.shown_key().as_deref() == Some(name.as_str()) {
                        this.open_channel(&name, cx);
                    }
                });
            },
            Err(error) => {
                if let Some(form) = &mut self.ch.new {
                    form.error = Some(error);
                }
                cx.notify();
            },
        }
    }

    pub(in crate::shell) fn new_channel_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let open = self.ch.new.is_some();
        let Some(form) = &self.ch.new else {
            return Dialog::new("new-channel", false).into_any_element();
        };
        let label = |text: String| div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text);
        let optional = |text: String| {
            div().flex().items_baseline().gap_1().child(label(text)).child(div().text_sm().text_color(theme.muted_foreground).child(t!("ch.optional").to_string()))
        };
        let hint = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text);
        let typed = clean_preview(&form.name.read(cx).text());
        let goal_name = form
            .goal
            .and_then(|n| company.home.goals.iter().find(|goal| goal.n == n))
            .map(|goal| t!("ch.goal", title = goal.title).into_owned())
            .unwrap_or_else(|| t!("ch.no_goal").to_string());
        let project_name = form
            .project
            .as_deref()
            .and_then(|id| company.projects.iter().find(|project| project.id == id))
            .map(|project| t!("ch.project", name = project.name).into_owned())
            .unwrap_or_else(|| t!("ch.no_project").to_string());
        let chip = |id: &'static str, text: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.0))
                .px_3()
                .py(px(5.0))
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .text_sm()
                .cursor_pointer()
                .hover(|this| this.border_color(theme.ring))
                .child(text)
                .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground))
        };
        let mut goals = DropdownMenu::new("nc-goal-menu", form.goal_menu)
            .width(px(260.0))
            .trigger(probed("nch-goal", chip("nch-goal", goal_name)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if let Some(form) = &mut this.ch.new {
                    form.goal_menu = *open;
                }
                cx.notify();
            }))
            .item(MenuItem::new(t!("ch.no_goal").to_string()).checked(form.goal.is_none()).on_select(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.ch.new {
                    form.goal = None;
                    form.goal_menu = false;
                }
                cx.notify();
            })));
        for goal in &company.home.goals {
            let n = goal.n;
            goals = goals.item(MenuItem::new(goal.title.clone()).checked(form.goal == Some(n)).on_select(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = &mut this.ch.new {
                        form.goal = Some(n);
                        form.goal_menu = false;
                    }
                    cx.notify();
                },
            )));
        }
        let mut projects = DropdownMenu::new("nc-project-menu", form.project_menu)
            .width(px(260.0))
            .trigger(probed("nch-project", chip("nch-project", project_name)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if let Some(form) = &mut this.ch.new {
                    form.project_menu = *open;
                }
                cx.notify();
            }))
            .item(MenuItem::new(t!("ch.no_project").to_string()).checked(form.project.is_none()).on_select(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.ch.new {
                    form.project = None;
                    form.project_menu = false;
                }
                cx.notify();
            })));
        for project in company.projects.iter().filter(|project| !project.hidden) {
            let id = project.id.clone();
            projects = projects.item(
                MenuItem::new(project.name.clone()).checked(form.project.as_deref() == Some(project.id.as_str())).on_select(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(form) = &mut this.ch.new {
                            form.project = Some(id.clone());
                            form.project_menu = false;
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        let member_chip = |face: AnyElement, name: String, role: Option<String>, on: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl_1()
                .pr_3()
                .py(px(3.0))
                .rounded_full()
                .border_1()
                .border_color(if on { brand::fox_orange() } else { theme.border })
                .text_sm()
                .child(face)
                .child(div().font_weight(FontWeight::MEDIUM).child(name))
                .children(role.map(|role| div().text_color(theme.muted_foreground).child(role)))
                .when(on, |this| this.child(div().text_xs().child("✓")))
        };
        let mut members: Vec<AnyElement> =
            vec![probed("nch-member-you", member_chip(self.user_avatar(18.0, theme), t!("common.you").into_owned(), None, true)).into_any_element()];
        for (ix, fox) in company.profiles.iter().filter(|fox| !fox.pending).enumerate() {
            let id = fox.id.clone();
            let on = form.members.contains(&fox.id);
            let role = fox.role.as_deref().map(crate::shell::organisms::workflow_chat::role_label);
            members.push(
                probed(
                    format!("nch-member-{ix}"),
                    member_chip(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0), fox.name.clone(), role, on)
                        .id(("nch-member", ix))
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = &mut this.ch.new
                                && !form.members.remove(&id)
                            {
                                form.members.insert(id.clone());
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
            );
        }
        let hire = probed(
            "nch-hire",
            div()
                .id("nch-hire")
                .px_3()
                .py(px(3.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_sm()
                .text_color(brand::fox_orange())
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .child(t!("ch.hire_for").to_string())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ch.new = None;
                    this.open_hire(None, window, cx);
                })),
        );
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("nch-footer-", &bounds))
            .child(Button::new("nch-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, _, cx| {
                this.ch.new = None;
                cx.notify();
            })))
            .child(Button::new("nch-create", t!("ch.create").to_string()).rounded_full().on_click(cx.listener(|this, _, _, cx| this.create_channel(cx))))
            .child(div().flex().items_center().text_xs().text_color(theme.muted_foreground).child("⌘↵"));
        Dialog::new("new-channel", open)
            .width(px(520.0))
            .title(t!("ch.new_channel").to_string())
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.ch.new = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    // ⌘↵ creates, from any box in the form (caught before the box takes the key).
                    .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        let keys = &event.keystroke;
                        if keys.key == "enter" && keys.modifiers.platform && !keys.modifiers.shift && !keys.modifiers.alt {
                            cx.stop_propagation();
                            this.create_channel(cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label(t!("ch.name").to_string()))
                            .child(probed("nch-name", form.name.clone()))
                            .child(hint(if typed.is_empty() {
                                t!("ch.lowercase").to_string()
                            } else {
                                t!("ch.lowercase_as", name = typed).into_owned()
                            })),
                    )
                    .child(div().flex().flex_col().gap_1().child(optional(t!("ch.what_for").to_string())).child(probed("nch-purpose", form.purpose.clone())))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(optional(t!("ch.linked_to").to_string()))
                            .child(div().flex().gap_2().child(goals).child(projects))
                            .child(hint(t!("ch.linked_hint").to_string())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label(t!("ch.members").to_string()))
                            .child(div().flex().flex_wrap().gap_2().children(members).child(hire))
                            .child(hint(t!("ch.members_hint").to_string())),
                    )
                    .child(probed(
                        "nch-updates",
                        Checkbox::new("nch-updates", form.task_updates).label(t!("ch.post_updates").to_string()).on_toggle({
                            let this = cx.entity().downgrade();
                            move |on, _, cx| {
                                let on = *on;
                                let _ = this.update(cx, |this, cx| {
                                    if let Some(form) = &mut this.ch.new {
                                        form.task_updates = on;
                                    }
                                    cx.notify();
                                });
                            }
                        }),
                    ))
                    .children(form.error.clone().map(|error| div().text_sm().text_color(brand::fox_orange()).child(error))),
            )
            .footer(footer)
            .into_any_element()
    }

    /// A channel's page: its header, posts by day, the composer, and the open thread.
    pub(in crate::shell) fn channel_page(&self, company: &CompanyView, name: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = company.channels.iter().find(|item| item.name == name) else {
            return quiet(&t!("ch.gone"), theme);
        };
        let now = loomfox_core::time::now_secs();
        let posts: &[Post] = self.ch.data.as_ref().filter(|data| data.name == name).map(|data| data.posts.as_slice()).unwrap_or(&[]);
        changes::note_items(&self.post_scope(company), posts.iter().map(|post| post.id.as_str()));
        let replies = |id: &str| posts.iter().filter(|post| post.thread.as_deref() == Some(id)).collect::<Vec<_>>();
        let tasks = named_tasks(company, posts);

        // Header: name, what it's for, its goal and project, and Link project…; at the right its
        // members' faces, Tasks, Files and ⋯.
        let goal = item.goal.and_then(|n| company.home.goals.iter().find(|goal| goal.n == n));
        let project = item.project.as_deref().and_then(|id| company.projects.iter().find(|project| project.id == id));
        let mut line: Vec<String> = Vec::new();
        // A task's channel shows its task in the chip; its purpose would only repeat it.
        if !item.purpose.is_empty() && item.task.is_none() {
            line.push(item.purpose.clone());
        }
        if let Some(goal) = goal {
            line.push(t!("ch.goal_line", title = goal.title).into_owned());
        }
        let sessions = self.ch.data.as_ref().filter(|data| data.name == name).map(|data| data.sessions.as_slice()).unwrap_or(&[]);
        match item.task {
            // A task's channel: "2 bots" (who it is for is in the chip).
            Some(_) if !item.members.is_empty() => line.push(crate::i18n::count(item.members.len(), "tch.bots")),
            Some(_) => {},
            None => line.extend(invited_line(item.members.len(), sessions.len())),
        }
        let link_label = match project {
            Some(project) => t!("ch.project_line", name = project.name).into_owned(),
            None => t!("ch.link_project").to_string(),
        };
        let mut link = DropdownMenu::new("ch-link-menu", self.ch.link_menu)
            .width(px(240.0))
            .trigger(probed(
                "ch-link",
                div()
                    .id("ch-link")
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(if project.is_some() { theme.muted_foreground } else { brand::fox_orange() })
                    .hover(|this| this.text_color(theme.foreground))
                    .child(link_label)
                    .child(icon(CHEVRON_DOWN).size(px(11.0)).text_color(if project.is_some() { theme.muted_foreground } else { brand::fox_orange() })),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ch.link_menu = *open;
                cx.notify();
            }));
        for choice in company.projects.iter().filter(|project| !project.hidden) {
            let id = choice.id.clone();
            link = link.item(
                MenuItem::new(choice.name.clone())
                    .checked(item.project.as_deref() == Some(choice.id.as_str()))
                    .on_select(cx.listener(move |this, _, _, cx| this.link_channel(Some(id.clone()), cx))),
            );
        }
        if item.project.is_some() {
            link = link.item(MenuItem::new(t!("ch.unlink").to_string()).on_select(cx.listener(|this, _, _, cx| this.link_channel(None, cx))));
        }
        // Its bot members; with none, the bots an untagged post goes to (every hired bot).
        let answering = match (item.members.is_empty(), who_answers(company, item, &[], None, "")) {
            (true, Answers::Bots(ids)) => ids,
            _ => item.members.clone(),
        };
        let members: Vec<&crate::data::FoxView> = answering.iter().filter_map(|id| company.profile(id)).collect();
        let toggle = cx.listener(|this, _, _, cx| {
            this.ch.panel = (this.ch.panel != Some(ChannelPanel::Details)).then_some(ChannelPanel::Details);
            this.ch.thread = None;
            this.direct.side = None;
            cx.notify();
        });
        let faces = probed(
            "ch-faces",
            div()
                .id("ch-faces")
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .child(div().flex().children(members.iter().take(4).enumerate().map(|(ix, fox)| {
                    div()
                        .when(ix > 0, |this| this.ml(px(-6.0)))
                        .rounded_full()
                        .border_2()
                        .border_color(theme.background)
                        .child(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 20.0))
                })))
                .child(div().text_xs().text_color(theme.muted_foreground).child(members.len().to_string()))
                .on_click(toggle),
        );
        // Each opens its own view; again closes it.
        let header_button = |id: &'static str, label: String, view: ChannelPanel, cx: &mut Context<Self>| {
            let on = self.ch.panel == Some(view);
            probed(
                id,
                Button::new(id, label)
                    .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Outline })
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ch.panel = (this.ch.panel != Some(view)).then_some(view);
                        this.ch.thread = None;
                        this.direct.side = None;
                        cx.notify();
                    })),
            )
        };
        let dir = item.dir.clone();
        let more = DropdownMenu::new("ch-more-menu", self.ch.more_menu)
            .width(px(220.0))
            .trigger(probed(
                "ch-more",
                div()
                    .id("ch-more")
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .text_color(theme.muted_foreground)
                    .hover(|this| this.bg(theme.accent))
                    .child("⋯"),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ch.more_menu = *open;
                cx.notify();
            }))
            .item(MenuItem::new(if self.ch.panel == Some(ChannelPanel::Details) { t!("ch.hide_details").to_string() } else { t!("ch.show_details").to_string() }).on_select(cx.listener(|this, _, _, cx| {
                this.ch.panel = (this.ch.panel != Some(ChannelPanel::Details)).then_some(ChannelPanel::Details);
                this.ch.thread = None;
                this.ch.more_menu = false;
                cx.notify();
            })))
            .item(MenuItem::new(t!("ch.show_folder").to_string()).on_select(cx.listener(move |this, _, _, cx| {
                this.ch.more_menu = false;
                crate::shell::organisms::projects::reveal(&dir);
                cx.notify();
            })));
        // Open task first in a task's channel; Archive last, set off. Delete is only on Archived.
        let more = match item.task.clone() {
            Some(id) => more.item(MenuItem::new(t!("tch.open_task", id = id).into_owned()).on_select(cx.listener(move |this, _, window, cx| {
                this.ch.more_menu = false;
                this.open_task_id(&id, window, cx);
            }))),
            None => more,
        };
        let archive = item.name.clone();
        let more = more.separator().item(MenuItem::new(t!("tch.archive_channel").to_string()).on_select(cx.listener(move |this, _, _, cx| {
            this.ch.more_menu = false;
            this.archive_channel(&archive, cx);
        })));
        let title = match project {
            Some(project) => format!("{} / # {}", project.name, item.name),
            None => format!("# {}", item.name),
        };
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px(px(crate::shell::templates::companies::PAGE_X))
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .min_w_0()
                            .child(div().min_w(px(120.0)).text_lg().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                            .children(self.task_chip(company, item, theme, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .children((!line.is_empty()).then(|| div().min_w_0().truncate().child(line.join(" · "))))
                            .children((!line.is_empty()).then(|| div().flex_none().child("·")))
                            .child(div().flex_none().child(link)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(faces)
                    .child(header_button("ch-tasks", t!("ch.tasks_n", n = tasks.len()).into_owned(), ChannelPanel::Tasks, cx))
                    .child(header_button("ch-files", t!("ch.files").to_string(), ChannelPanel::Files, cx))
                    .child(more),
            );

        // Posts: those shown in the channel (not in a thread, or also sent here), by day.
        let shown: Vec<&Post> = posts.iter().filter(|post| post.in_channel()).collect();
        let ready = self.ch.data.as_ref().is_some_and(|data| data.name == name);
        let cards = company.home.approvals.len() + company.home.channel_runs.len();
        let frame = if ready { self.list_frame(&self.ch.scroll, name, &shown, name, None, cards, cx) } else { Frame::default() };
        // The New line, above the first of others' posts you haven't read.
        let mut line = frame.line;
        let mut body: Vec<AnyElement> = Vec::new();
        // Where each post sits in `body`, for its arrival (see `arrive`).
        let mut posted: Vec<(usize, String, Entry)> = Vec::new();
        let mut last_day = String::new();
        // A task's card once, at its first mention as the column shows them: each post, then the
        // answers under it; later mentions keep only the task's link.
        let no_made = std::collections::HashMap::new();
        let made = self.ch.data.as_ref().filter(|data| data.name == name).map_or(&no_made, |data| &data.made);
        let owners = card_owners(
            posts.iter().filter(|post| post.in_channel()).flat_map(|post| {
                let thread = replies(&post.id);
                std::iter::once(post).chain(inline_answers(company, name, &thread, made).0)
            }),
            made,
        );
        // A run's skill changes: one card, where its first change was recorded.
        let (skill_cards, skill_folded) = crate::shell::organisms::chat_cards::skill_groups(posts);
        // Approvals filed here sit among the posts at their own times.
        let mut cards = crate::shell::organisms::chat_cards::stream_cards(&company.home.approvals, &company.home.channel_runs, &item.name).into_iter().peekable();
        let mut card_rows = |before: Option<u64>, body: &mut Vec<AnyElement>, last_day: &mut String, cx: &mut Context<Self>| {
            while let Some((at, card)) = cards.next_if(|(at, _)| before.is_none_or(|before| *at <= before)) {
                let day = crate::shell::organisms::home_work::day_word(at, now);
                if day != *last_day {
                    body.push(day_divider(&day, theme));
                    *last_day = day;
                }
                use crate::shell::organisms::chat_cards::StreamCard;
                let n = match card {
                    StreamCard::RunEnded(n) => {
                        // A run that posted here has its trace and how it went under its post.
                        if posts.iter().any(|post| post.run == Some(n)) {
                            continue;
                        }
                        if let Some(run) = company.home.channel_runs.iter().find(|run| run.n == n) {
                            body.push(self.run_post(company, run, theme, cx));
                        }
                        continue;
                    },
                    StreamCard::Ask(n) | StreamCard::Granted(n) => n,
                };
                let Some(ask) = company.home.approvals.iter().find(|ask| ask.n == n) else { continue };
                match card {
                    StreamCard::Ask(_) => body.push(self.approval_post(company, ask, now, theme, cx)),
                    StreamCard::Granted(_) => body.extend(self.granted_post(company, ask, theme, cx)),
                    StreamCard::RunEnded(_) => {},
                }
            }
        };
        for (ix, post) in posts.iter().enumerate().filter(|(_, post)| post.in_channel()) {
            let when = loomfox_core::time::parse_rfc3339(&post.ts).unwrap_or(0);
            card_rows(Some(when), &mut body, &mut last_day, cx);
            if skill_folded.contains(&post.id) {
                continue;
            }
            let day = crate::shell::organisms::home_work::day_word(when, now);
            if day != last_day {
                body.push(day_divider(&day, theme));
                last_day = day;
            }
            if line.is_some_and(|since| when > since && from_others(post)) {
                line = None;
                body.push(self.new_line(&self.ch.scroll, "ch-new-line"));
            }
            if let Some(changes) = skill_cards.get(&post.id) {
                body.push(self.skills_post(company, post, changes, theme, cx));
                continue;
            }
            let root = post.thread.clone().unwrap_or_else(|| post.id.clone());
            let thread = if post.thread.is_some() { Vec::new() } else { replies(&post.id) };
            // Under the post, as the board draws it: each bot's first answer, and a bot held for
            // your OK with its Allow; the rest sits behind "N more in thread".
            let (inline, rest) = inline_answers(company, name, &thread, made);
            let open = self.ch.thread.as_deref() == Some(root.as_str());
            // Under a post asking the lead for something that reads like a workflow.
            let draft_chip = crate::shell::organisms::workflow_chat::asks_for_a_workflow(company, post).then(|| {
                let (channel, text) = (item.name.clone(), post.text.clone());
                probed(
                    format!("ch-draft-{ix}"),
                    Button::new(("ch-draft", ix), t!("ch.draft_workflow").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.draft_from_post(channel.clone(), text.clone(), window, cx);
                        },
                    )),
                )
            });
            let open_thread = move |root: String| {
                move |this: &mut Shell, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Shell>| {
                    cx.stop_propagation();
                    this.ch.thread = Some(root.clone());
                    this.ch.task_draft = None;
                    this.direct.side = None;
                    cx.notify();
                }
            };
            let replies_line = if post.thread.is_some() {
                // A reply also sent here: where it came from.
                Some(probed(
                    format!("ch-replies-{ix}"),
                    div()
                        .id(("ch-replies", ix))
                        .mt_1()
                        .text_xs()
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(|this| this.text_color(theme.foreground))
                        .child(t!("ch.replied_thread").to_string())
                        .on_click(cx.listener(open_thread(root.clone()))),
                ))
            } else {
                (!rest.is_empty()).then(|| {
                    let thread = &rest;
                    let last = thread.last().and_then(|reply| loomfox_core::time::parse_rfc3339(&reply.ts)).unwrap_or(when);
                    let mut by: Vec<&str> = Vec::new();
                    for reply in thread {
                        if !by.contains(&reply.by.as_str()) && reply.by != channel::LOOMFOX {
                            by.push(reply.by.as_str());
                        }
                    }
                    let faces = by.into_iter().take(3).enumerate().map(|(n, id)| {
                        let face = if id == GOD {
                            self.user_avatar(16.0, theme)
                        } else {
                            let fox = company.profile(id);
                            crate::shell::molecules::foxes::fox_avatar(fox.map(|fox| fox.name.as_str()).unwrap_or(id), fox.and_then(|fox| fox.portrait.as_ref()), 16.0)
                        };
                        div().when(n > 0, |this| this.ml(px(-4.0))).child(face)
                    });
                    probed(
                        format!("ch-replies-{ix}"),
                        div().flex().mt_1().child(
                            div()
                                .id(("ch-replies", ix))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(brand::panel_raised())
                                .text_xs()
                                .cursor_pointer()
                                .hover(|this| this.bg(theme.accent))
                                .child(div().flex().children(faces))
                                .child(div().text_color(brand::fox_orange()).font_weight(FontWeight::MEDIUM).child(match (inline.is_empty(), thread.len()) {
                                    (true, 1) => t!("ch.reply_one").to_string(),
                                    (true, n) => t!("ch.replies", n = n).into_owned(),
                                    (false, n) => t!("ch.more_thread", n = n).into_owned(),
                                }))
                                .child(div().text_color(theme.muted_foreground).child(t!("ch.last", ago = crate::i18n::ago(last, now)).into_owned()))
                                .on_click(cx.listener(open_thread(root.clone()))),
                        ),
                    )
                })
            };
            // With answers shown under the post, "N more in thread" follows them.
            // With nothing more, "Reply in thread", so the thread is always one click away.
            let (replies_line, more_line) = if inline.is_empty() {
                (replies_line, None)
            } else {
                let more = replies_line.unwrap_or_else(|| {
                    probed(
                        format!("ch-replies-{ix}"),
                        div().flex().mt_1().child(
                            div()
                                .id(("ch-replies", ix))
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .text_color(brand::fox_orange())
                                .hover(|this| this.bg(theme.accent))
                                .child(t!("ch.reply_in_thread").to_string())
                                .on_click(cx.listener(open_thread(root.clone()))),
                        ),
                    )
                });
                (None, Some(more))
            };
            let footer = (draft_chip.is_some() || replies_line.is_some())
                .then(|| div().flex().flex_col().gap_1().children(replies_line).children(draft_chip.map(|chip| div().mt_1().child(chip))).into_any_element());
            posted.push((body.len(), post.id.clone(), arrival_of(post)));
            body.push(self.post_row(company, post, ix, open, &owners, footer, theme, cx));
            if post.thread.is_none() && !thread.is_empty() {
                // Ids apart from the stream's and the thread panel's rows.
                for (n, answer) in inline.iter().enumerate() {
                    posted.push((body.len(), answer.id.clone(), arrival_of(answer)));
                    body.push(self.post_row(company, answer, 20_000 + ix * 64 + n, open, &owners, None, theme, cx));
                }
                // Lined up with the answers' words (the link has its own 8px inset).
                body.extend(more_line.map(|more| div().pl(px(40.0)).child(more).into_any_element()));
                body.extend(self.answer_chips(company, name, &post.id, &thread, cx).map(|chips| div().pl(px(48.0)).child(chips).into_any_element()));
            }
        }
        card_rows(None, &mut body, &mut last_day, cx);
        if line.is_some() && frame.unread > 0 {
            body.push(self.new_line(&self.ch.scroll, "ch-new-line"));
        }
        // Your posts on their way, then the bots your mention woke, at the foot of the stream.
        let waking = self.waking_rows(company, name, None, theme, cx);
        arrive::play_in(&stream_list(&company.path, name), &mut body, &posted, !waking.is_empty(), cx);
        body.extend(self.pending_rows(company, name, None, theme, cx));
        body.extend(waking);
        if self.ch.data.as_ref().is_none_or(|data| data.name != name) {
            // Not read yet: rows shaped like posts, never "No messages yet" first.
            body = vec![div().w_full().child(probed("ch-loading", div().w_full().child(chat::loading_posts("ch-loading", cx)))).into_any_element()];
        } else if body.is_empty() {
            body.push(quiet(&empty_line(company, item), theme));
        }
        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                // The bar and the jump to the latest float over the stream, not in it.
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        ScrollArea::new("ch-scroll")
                            .track_scroll(&self.ch.scroll.handle)
                            .flex_1()
                            .min_h_0()
                            // Few posts sit at the bottom, by the composer, as in a chat.
                            .child(selectable_text::area(&self.ch.select, "ch-stream", div().flex().flex_col().gap_3().px_6().py_4().children(body), cx)),
                    )
                    .children(self.new_messages_bar(&self.ch.scroll, frame, Page::Channel(name.to_string()), "ch", cx))
                    .children(self.jump_to_latest(&self.ch.scroll, frame, Some(Page::Channel(name.to_string())), "ch", theme, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(crate::shell::templates::companies::PAGE_X))
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(self.archive_offer(company, item, theme, cx))
                    .children(self.heads_up(false, theme))
                    .children(self.ch.notice.clone().map(|notice| probed("ch-notice", div().text_xs().text_color(brand::fox_orange()).child(notice))))
                    // A card's Allow that was refused (changed since shown, already decided): said
                    // here, never a click that seems to do nothing.
                    .children(self.co.error.clone().map(|error| probed("ch-error", div().text_xs().text_color(brand::fox_orange()).child(error))))
                    .child(self.channel_composer(company, false, &t!("ch.composer", name = item.name), theme, cx)),
            );
        let side = self.direct.side.as_deref().filter(|side| *side == name).and_then(|_| self.direct_side_panel(company, theme, cx));
        // A hire proposal's Details first: it is what you just opened.
        let panel = self
            .proposal_panel(company, theme, cx)
            .or(side)
            .or_else(|| self.chat_task_draft_panel(company, theme, cx))
            .or_else(|| {
                self.ch.thread.clone().and_then(|root| {
                    let first = posts.iter().find(|post| post.id == root)?;
                    Some(self.thread_panel(company, item, first, &replies(&root), theme, cx))
                })
            })
            .or_else(|| self.ch.panel.map(|view| self.channel_panel(company, item, &tasks, view, theme, cx)));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            // The thread's left edge is dragged against this page's bounds.
            .on_drag_move::<DraggedThreadEdge>(cx.listener(|this, event: &gpui::DragMoveEvent<DraggedThreadEdge>, _, cx| {
                let page = event.bounds.size.width.into();
                let width = crate::ui_state::clamp_thread_width(f32::from(event.bounds.right() - event.event.position.x), page);
                if this.projects.state.view.thread_width != Some(width) {
                    this.projects.state.view.thread_width = Some(width);
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, _: &DraggedThreadEdge, _, _| this.projects.state.save()))
            .child(main)
            .children(panel).children(self.attach_preview(theme, cx)).children(self.picture_view(theme, cx)).into_any_element()
    }

    /// The pictures of the post whose picture is open.
    fn viewing_pictures(&self) -> Vec<std::path::PathBuf> {
        let Some((post, _)) = &self.ch.viewing else { return Vec::new() };
        self.ch.data.as_ref().and_then(|data| data.files.get(post)).into_iter().flatten().filter(|path| is_image(path)).cloned().collect()
    }

    /// A post's picture, large over the channel: its name, which of how many and its size,
    /// with the others a step away (‹ ›, or the arrow keys), Show in folder, and Close (Esc, or a
    /// click outside it).
    fn picture_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, k) = self.ch.viewing.clone()?;
        let pictures = self.viewing_pictures();
        let path = pictures.get(k)?.clone();
        let count = pictures.len();
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let facts = image_facts(&path);
        let about = if facts.is_empty() { t!("ch.of", at = k + 1, total = count).into_owned() } else { t!("ch.of_facts", at = k + 1, total = count, facts = facts).into_owned() };
        let step = move |by: isize| {
            move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                if let Some((_, k)) = &mut this.ch.viewing {
                    *k = (*k as isize + by).rem_euclid(count as isize) as usize;
                }
                cx.notify();
            }
        };
        let arrow = |id: &'static str, glyph: &'static str, by: isize, cx: &mut Context<Self>| {
            probed(
                id,
                div()
                    .id(id)
                    .flex_none()
                    .size(px(36.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(brand::panel_raised())
                    .border_1()
                    .border_color(theme.border)
                    .text_lg()
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(glyph)
                    .on_click(cx.listener(step(by))),
            )
        };
        let shown = path.clone();
        let bar = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                    .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(about)),
            )
            .child(probed(
                "ch-picture-reveal",
                Button::new("ch-picture-reveal", t!("ch.show_in_folder").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Xs).rounded_full().on_click(cx.listener(
                    move |_, _, _, cx| {
                        cx.stop_propagation();
                        crate::shell::organisms::projects::reveal(&shown);
                    },
                )),
            ))
            .child(probed(
                "ch-picture-close",
                Button::new("ch-picture-close", t!("ch.close_esc_word").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).rounded_full().on_click(cx.listener(
                    |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ch.viewing = None;
                        cx.notify();
                    },
                )),
            ));
        let picture = div()
            .id("ch-picture-shown")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            // A click on the picture itself leaves it open.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(gpui::img(path).max_w_full().max_h_full().object_fit(gpui::ObjectFit::Contain));
        let view = div()
                .id("ch-picture-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                // Esc closes it and ← → step through the post's pictures (it takes focus on open).
                .track_focus(&self.ch.viewing_focus)
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                    let by = match event.keystroke.key.as_str() {
                        "escape" => {
                            this.ch.viewing = None;
                            cx.notify();
                            return;
                        },
                        "left" => -1,
                        "right" => 1,
                        _ => return,
                    };
                    if let Some((_, k)) = &mut this.ch.viewing {
                        *k = (*k as isize + by).rem_euclid(count as isize) as usize;
                    }
                    cx.notify();
                }))
                .bg(theme.background.opacity(0.97))
                .flex()
                .flex_col()
                .gap_3()
                .p_6()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ch.viewing = None;
                    cx.notify();
                }))
                .child(bar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .gap_4()
                        .when(count > 1, |this| this.child(arrow("ch-picture-prev", "‹", -1, cx)))
                        .child(picture)
                        .when(count > 1, |this| this.child(arrow("ch-picture-next", "›", 1, cx))),
                );
        // Over the channel and its side panel, above the posts' own layers.
        Some(gpui::deferred(view).with_priority(3).into_any_element())
    }

    /// The channel's details at the right: who is in it (with Invite a bot), the tasks its posts
    /// name, workflows that post here, and its folders.
    /// `view` picks what shows: all of it, or only the tasks or only the files.
    fn channel_panel(&self, company: &CompanyView, item: &Channel, tasks: &[&WorktreeRow], view: ChannelPanel, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sessions = self.ch.data.as_ref().filter(|data| data.name == item.name).map(|data| data.sessions.as_slice()).unwrap_or(&[]);
        let members: Vec<AnyElement> = item.members.iter().filter_map(|id| company.profile(id)).enumerate().map(|(ix, fox)| {
            let state = crate::shell::templates::companies::worker_state(fox, &company.home);
            let id = fox.id.clone();
            probed(
                format!("ch-member-{ix}"),
                div()
                    .id(("ch-member", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 24.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(fox.name.clone()))
                            .children({
                                // Its role, and how many of its runs worked here.
                                let worked = sessions.iter().filter(|(_, by)| *by == fox.id).count();
                                let mut words: Vec<String> = fox.role.clone().into_iter().collect();
                                if worked > 0 {
                                    words.push(crate::shell::templates::companies::plural(worked, "session", "sessions"));
                                }
                                (!words.is_empty()).then(|| div().text_xs().text_color(theme.muted_foreground).truncate().child(words.join(" · ")))
                            }),
                    )
                    .child(div().flex_none().child(crate::shell::templates::companies::status_label(state, format!("ch-member-{}", fox.id), theme, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(Page::Worker(id.clone()), cx))),
            )
        }).collect();
        let outside: Vec<&crate::data::FoxView> =
            company.profiles.iter().filter(|fox| !fox.pending && !item.members.contains(&fox.id)).collect();
        let mut invite = DropdownMenu::new("ch-invite-menu", self.ch.invite_menu)
            .full_width(true)
            .width(px(260.0))
            .trigger(probed(
                "ch-invite",
                div()
                    .id("ch-invite")
                    .w_full()
                    .flex()
                    .justify_center()
                    .py(px(7.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .child(t!("ch.invite").to_string()),
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ch.invite_menu = *open;
                cx.notify();
            }));
        for fox in &outside {
            let id = fox.id.clone();
            let label = match &fox.role {
                Some(role) => format!("{} · {role}", fox.name),
                None => fox.name.clone(),
            };
            invite = invite.item(MenuItem::new(label).on_select(cx.listener(move |this, _, _, cx| this.invite_bot(&id, cx))));
        }
        if !outside.is_empty() {
            invite = invite.separator();
        }
        invite = invite.item(MenuItem::new(t!("ch.hire_someone").to_string()).on_select(cx.listener(|this, _, window, cx| {
            this.ch.invite_menu = false;
            this.open_hire(None, window, cx);
        })));
        let task_rows: Vec<AnyElement> = tasks
            .iter()
            .filter_map(|row| row.task.as_ref().map(|task| (row, task)))
            .enumerate()
            .map(|(ix, (_, task))| {
                let id = task.id.clone().unwrap_or_default();
                probed(
                    format!("ch-panel-task-{ix}"),
                    div()
                        .id(("ch-panel-task", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(7.0))
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(crate::shell::atoms::task_key::task_key(id.clone(), px(12.0)).text_color(theme.muted_foreground))
                        .child(div().flex_1().min_w_0().text_sm().truncate().child(task.title.clone()))
                        .child(task_badge(company, task, format!("ch-panel-task-{ix}"), theme, cx))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_task_id(&id, window, cx))),
                )
            })
            .collect();
        let workflows: Vec<AnyElement> = company
            .workflows
            .iter()
            .filter(|flow| flow.works_in.channel.as_deref() == Some(item.name.as_str()))
            .map(|flow| {
                // Where each step stands in the workflow's latest run.
                let states = company
                    .workflow_runs
                    .get(&flow.id)
                    .and_then(|runs| runs.first())
                    .map(|run| loomfox_core::workflow_run::step_states(run, flow.steps.len()))
                    .unwrap_or_default();
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(flow.steps.iter().enumerate().map(|(n, step)| {
                        // A step's state is its task-state shape and word; nothing for one not reached.
                        let state = states
                            .get(n)
                            .filter(|state| **state != loomfox_core::workflow_run::StepState::Queued)
                            .map(|state| crate::shell::organisms::workflow_status::step_glyph(*state));
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py(px(7.0))
                            .rounded_lg()
                            .border_1()
                            .border_color(theme.border)
                            .child(div().flex_none().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child((n + 1).to_string()))
                            .child(div().flex_1().min_w_0().text_sm().truncate().child(step.title.clone()))
                            .children(state.map(|glyph| {
                                probed(
                                    format!("ch-step-{}-{n}", flow.id),
                                    div().flex_none().text_xs().child(crate::shell::molecules::task_state::glyph_word(
                                        glyph,
                                        glyph.label(),
                                        format!("ch-step-{}-{n}", flow.id),
                                        theme,
                                        cx,
                                    )),
                                )
                            }))
                    }))
                    .into_any_element()
            })
            .collect();
        // Opens the folder in Finder; the UI never shows a raw path.
        let folder_line = |id: &'static str, text: String, path: std::path::PathBuf, cx: &mut Context<Self>| {
            probed(
                id,
                Button::new(id, text)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |_, _, _, _| crate::shell::organisms::projects::reveal(&path))),
            )
        };
        let project = item.project.as_deref().and_then(|id| company.projects.iter().find(|project| project.id == id));
        // The view's first heading carries the panel's ×.
        let close = probed(
            "ch-panel-close",
            div()
                .id("ch-panel-close")
                .px_1()
                .cursor_pointer()
                .text_color(theme.muted_foreground)
                .hover(|this| this.text_color(theme.foreground))
                .child("×")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ch.panel = None;
                    cx.notify();
                })),
        );
        let details = view == ChannelPanel::Details;
        let who = details.then(|| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                // No bot members: a post naming nobody goes to every hired bot, so say who.
                .when(item.members.is_empty(), |this| {
                    let words = match who_answers(company, item, &[], None, "") {
                        Answers::Bots(ids) => t!("ch.answers_all_bots", line = answers_line(company, &Answers::Bots(ids))).into_owned(),
                        _ => t!("ch.no_members").to_string(),
                    };
                    this.child(div().text_xs().text_color(theme.muted_foreground).child(words))
                })
                .children(members)
                .child(div().w_full().flex().flex_col().child(invite))
        });
        let linked = self.linked_task(company, item, theme, cx);
        let task_list = (details || view == ChannelPanel::Tasks).then(|| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                .children(linked)
                .when(task_rows.is_empty() && item.task.is_none(), |this| this.child(div().text_xs().text_color(theme.muted_foreground).child(t!("ch.no_task").to_string())))
                .children(task_rows)
        });
        let files = (details || view == ChannelPanel::Files).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(folder_line("ch-files-channel", t!("tch.channel_folder").to_string(), item.dir.clone(), cx))
                .children(project.map(|project| folder_line("ch-files-project", t!("tch.project_folder", name = project.name).into_owned(), project.path.clone(), cx)))
        });
        // Groups (who is in it, tasks, workflows, folders) part with a line, no captions.
        let mut groups: Vec<AnyElement> = Vec::new();
        let parts = who
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain(task_list.map(IntoElement::into_any_element))
            .chain(if details { workflows } else { Vec::new() })
            .chain(files.map(IntoElement::into_any_element));
        for part in parts {
            if !groups.is_empty() {
                groups.push(div().w_full().h(px(1.0)).bg(theme.border).into_any_element());
            }
            groups.push(part);
        }
        probed(
            "ch-panel",
            div()
                .flex_none()
                .w(px(300.0))
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(
                    ScrollArea::new("ch-panel-scroll").flex_1().min_h_0().child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .p_4()
                            .child(div().flex().justify_end().child(close))
                            .children(groups),
                    ),
                ),
        )
    }

    /// Runs the skill `note` names off the UI thread, with an installed agent that can be held to
    /// reading the company folder ([`loomfox_core::agents::Caps::read_only_run`]): the default
    /// agent when it can, else the first that can. Its answer lands in your notes; a failure is
    /// shown under the note with Try again. With agents installed but none that can (Codex), the
    /// note stays a plain note and says why.
    fn run_note_skill(&mut self, note: Post, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let (company_path, globe) = (company.path.clone(), company.globe.clone());
        let installed = self.installed_agents();
        let able = |spec: &&AgentSpec| spec.caps.read_only_run;
        let default = self.agents.default_agent().filter(|spec| spec.caps.read_only_run);
        let agent = default.or_else(|| installed.iter().find(able).cloned());
        let id = note.id.clone();
        let Some(agent) = agent else {
            let names: Vec<String> = self.agents.specs.iter().filter(able).map(|spec| spec.name.clone()).take(1).collect();
            let needs = names.first().cloned().unwrap_or_else(|| t!("ch.agent_that_can").to_string());
            if installed.is_empty() {
                self.ch.skill_runs.insert(id, SkillRun::Failed(t!("ch.needs_agent", needs = needs).into_owned()));
            } else {
                self.ch.notice = Some(format!("{}.", loomfox_core::notes_skill::CANT_READ_ONLY));
            }
            cx.notify();
            return;
        };
        let scratch = loomfox_core::hire::scratch_dir(&crate::ui_state::state_dir().unwrap_or_else(std::env::temp_dir));
        self.ch.skill_runs.insert(id.clone(), SkillRun::Running);
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let (program, path) = crate::shell::pages::hire_page::agent_program(&agent.command)?;
            let runner = loomfox_core::notes_skill::Agent { caps: agent.caps, program: &program, path: &path, model: "", ollama: None };
            loomfox_core::notes_skill::run(&company_path, &globe, &note, &runner, &scratch, crate::shell::pages::hire_page::DRAFT_TIMEOUT)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.ch.skill_runs.remove(&id);
                    },
                    Err(error) => {
                        let short: String = error.lines().next().unwrap_or_default().chars().take(160).collect();
                        this.ch.skill_runs.insert(id.clone(), SkillRun::Failed(short.trim_end_matches('.').to_string()));
                    },
                }
                this.load_channel(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Direct section's row for your notes.
    pub(in crate::shell) fn notes_row(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.co.page == Page::Notes;
        let unread = self.unread(company, loomfox_core::unread::NOTES);
        probed(
            "co-notes",
            div()
                .id("co-notes")
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |this| this.bg(theme.accent).text_color(theme.accent_foreground))
                .hover(|this| this.bg(theme.accent))
                .child(self.user_avatar(18.0, theme))
                .child(div().truncate().child(t!("common.you")))
                .child(div().flex_1().text_xs().text_color(theme.muted_foreground).child(t!("co.notes")))
                .children(crate::shell::templates::companies::unread_badge(unread, "co-unread-notes".to_string(), cx))
                .on_click(cx.listener(|this, _, _, cx| this.open_notes(cx))),
        )
    }

    /// Your notes: what you wrote, by day, each with who it went to and Send to #….
    pub(in crate::shell) fn notes_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = loomfox_core::time::now_secs();
        // Notes come in through their keyed list (below), not as arrivals of their own.
        let posts: &[Post] = self.ch.data.as_ref().filter(|data| data.name == NOTES).map(|data| data.posts.as_slice()).unwrap_or(&[]);
        let pinned_n = self.company_ui().pinned.len();
        let header = crate::shell::pages::direct::dm_header(
            self.user_avatar(28.0, theme),
            t!("ch.notes_title").to_string(),
            t!("ch.notes_line").to_string(),
            theme,
        )
        .child(probed(
            "nt-pinned-toggle",
            Button::new("nt-pinned-toggle", t!("ch.pinned", n = pinned_n).into_owned())
                .variant(if self.ch.pinned_only { ButtonVariant::Secondary } else { ButtonVariant::Outline })
                .size(ButtonSize::Sm)
                .rounded_full()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ch.pinned_only = !this.ch.pinned_only;
                    cx.notify();
                })),
        ))
        .child(probed(
            "nt-skills",
            Button::new("nt-skills", t!("ch.your_skills", n = self.ch.skills.len()).into_owned())
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Sm)
                .rounded_full()
                .on_click(cx.listener(|this, _, window, cx| {
                    let composer = this.ch.composer.clone();
                    if composer.read(cx).text().trim().is_empty() {
                        composer.update(cx, |input, cx| input.set_text("/", window, cx));
                    }
                    let handle = composer.focus_handle(cx);
                    window.focus(&handle, cx);
                })),
        ));
        // Keyed, so a pin slides up from its note into Pinned and a new note comes in.
        let mut body: Vec<(String, Option<String>, AnyElement)> = Vec::new();
        let pinned = self.company_ui().pinned;
        // Pinned skill answers first, newest pin on top; one gone from the notes is skipped.
        let pins: Vec<(String, Option<String>, AnyElement)> = pinned
            .iter()
            .filter_map(|id| posts.iter().find(|post| &post.id == id))
            .enumerate()
            .map(|(n, answer)| {
                let card = probed(
                    format!("nt-pinned-{n}"),
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(answer.by_name.clone()))
                        .child(div().text_sm().line_height(px(21.0)).child(self.chat_text(&format!("pin-{}", answer.id), &answer.text, Some(company), theme, cx)))
                        .child(self.answer_actions(answer, &format!("top-{n}"), &pinned, theme, cx)),
                );
                // It slides from the note it answers (the answer shows inside that note's row).
                let from = answer.thread.clone().unwrap_or_else(|| answer.id.clone());
                (format!("pin-{}", answer.id), Some(format!("post-{from}")), card)
            })
            .collect();
        // Pinned answers lead the notes, with no heading of their own.
        body.extend(pins);
        let mut last_day = String::new();
        let owners = card_owners(posts.iter().filter(|post| post.thread.is_none()), &std::collections::HashMap::new());
        for (ix, post) in posts.iter().enumerate().filter(|(_, post)| post.thread.is_none() && !self.ch.pinned_only) {
            let when = loomfox_core::time::parse_rfc3339(&post.ts).unwrap_or(0);
            let day = crate::shell::organisms::home_work::day_word(when, now);
            if day != last_day {
                body.push((format!("day-{day}"), None, day_divider(&day, theme)));
                last_day = day;
            }
            let sent_to: Vec<String> = post
                .mentions
                .iter()
                .map(|id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone()))
                .collect();
            let mut menu = DropdownMenu::new(("nt-send-menu", ix), self.ch.send_menu == Some(ix))
                .width(px(220.0))
                .trigger(probed(
                    format!("nt-send-{ix}"),
                    action_chip(SharedString::from(format!("nt-send-{ix}")), theme)
                        .child(t!("ch.send_to_channel").to_string())
                        .child(icon(CHEVRON_DOWN).size(px(11.0)).text_color(theme.muted_foreground)),
                ))
                .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                    this.ch.send_menu = open.then_some(ix);
                    cx.notify();
                }));
            for item in &company.channels {
                let (name, text) = (item.name.clone(), post.text.clone());
                menu = menu.item(MenuItem::new(format!("# {}", item.name)).on_select(cx.listener(move |this, _, _, cx| {
                    this.ch.send_menu = None;
                    this.post_text(name.clone(), text.clone(), None, None, cx);
                })));
            }
            let skill_name = loomfox_core::notes_skill::parse(&post.text).map(|(name, _)| name.to_string());
            let answers: Vec<AnyElement> = posts
                .iter()
                .filter(|answer| answer.thread.as_deref() == Some(post.id.as_str()) && answer.by.starts_with(loomfox_core::notes_skill::BY))
                .enumerate()
                .map(|(k, answer)| {
                    let mut line = t!("ch.skill_ran", name = answer.by_name).into_owned();
                    if let Some(micros) = answer.usd_micros {
                        line.push_str(&format!(" · {}", crate::shell::templates::companies::dollars(micros as f64 / 1_000_000.0)));
                    }
                    // The answer is a card under the note, as on the board.
                    div()
                        .mt_2()
                        .max_w(px(560.0))
                        .px_3()
                        .py(px(10.0))
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(brand::panel_raised())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(line))
                        .child(div().text_sm().line_height(px(21.0)).child(self.chat_text(&format!("answer-{}", answer.id), &answer.text, Some(company), theme, cx)))
                        .child(self.answer_actions(answer, &format!("{ix}-{k}"), &pinned, theme, cx))
                        .into_any_element()
                })
                .collect();
            let state = self.ch.skill_runs.get(&post.id).cloned().zip(skill_name.clone()).map(|(run, name)| match run {
                SkillRun::Running => probed(
                    format!("nt-running-{ix}"),
                    div().mt_1().text_xs().text_color(theme.muted_foreground).child(t!("ch.running_skill", name = name).into_owned()),
                ),
                SkillRun::Failed(why) => {
                    let note = post.clone();
                    div()
                        .mt_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(probed(
                            format!("nt-failed-{ix}"),
                            div().text_xs().text_color(brand::fox_orange()).child(t!("ch.skill_failed", name = name, why = why).into_owned()),
                        ))
                        .child(probed(
                            format!("nt-retry-{ix}"),
                            Button::new(("nt-retry", ix), t!("ch.try_again").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if !this.ch.skill_runs.values().any(|run| *run == SkillRun::Running) {
                                        this.run_note_skill(note.clone(), cx);
                                    }
                                }),
                            ),
                        ))
                        .into_any_element()
                },
            });
            // Tasks made from the note (or its answers): Loomfox's line under it names each.
            let made: Vec<AnyElement> = posts
                .iter()
                .filter(|item| item.thread.as_deref() == Some(post.id.as_str()) && item.by == channel::LOOMFOX)
                .flat_map(|item| channel::task_ids(&item.text))
                .filter_map(|id| task_row(company, &id).map(|row| (id, row)))
                .enumerate()
                .map(|(k, (id, row))| self.post_task_card(company, row, &id, &format!("nt-{ix}-{k}"), theme, cx))
                .collect();
            let made_line = (!made.is_empty()).then(|| {
                probed(format!("nt-made-{ix}"), div().mt_1().text_xs().text_color(theme.muted_foreground).child(t!("ch.made_task_note").to_string()))
            });
            // A skill's note with its answer: the answer card carries Pin and Make a task.
            let answered = !answers.is_empty();
            let footer = div()
                .flex()
                .flex_col()
                .children(answers)
                .children(state)
                .children(made)
                .children(made_line)
                .when(!answered, |this| this.child(
                    div()
                .flex()
                .items_center()
                .gap_3()
                .mt_1()
                .child(self.answer_actions(post, &format!("note-{ix}"), &pinned, theme, cx))
                .children(sent_line(&sent_to).map(|line| {
                    let line = selectable_text::text(&self.ch.select, format!("sent-{}", post.id), StyledText::new(SharedString::from(line)));
                    probed(format!("nt-sent-{ix}"), div().text_xs().text_color(theme.muted_foreground).child(line))
                }))
                .when(!company.channels.is_empty(), |this| this.child(menu)),
                ))
                .into_any_element();
            body.push((format!("post-{}", post.id), None, self.post_row(company, post, ix, false, &owners, Some(footer), theme, cx)));
        }
        if self.ch.data.as_ref().is_none_or(|data| data.name != NOTES) {
            body = vec![("loading".into(), None, div().w_full().child(probed("nt-loading", div().w_full().child(chat::loading_posts("nt-loading", cx)))).into_any_element())];
        } else if body.is_empty() {
            body.push(("empty".into(), None, quiet(&t!("ch.notes_empty"), theme)));
        }
        let list = format!("notes-{}", company.path.display());
        let ready = self.ch.data.as_ref().is_some_and(|data| data.name == NOTES);
        let shown: Vec<&Post> = posts.iter().collect();
        let frame = if ready { self.list_frame(&self.ch.scroll, NOTES, &shown, NOTES, None, pinned_n, cx) } else { Frame::default() };
        let column = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(ScrollArea::new("nt-scroll").track_scroll(&self.ch.scroll.handle).flex_1().min_h_0().child({
                        let notes = div().px_6().py_4().child(crate::shell::atoms::list_motion::motion_list_from(&list, body, 12.0, cx));
                        selectable_text::area(&self.ch.select, "nt", notes, cx)
                    }))
                    .children(self.jump_to_latest(&self.ch.scroll, frame, Some(Page::Notes), "nt", theme, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(crate::shell::templates::companies::PAGE_X))
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(self.ch.notice.clone().map(|notice| probed("ch-notice", div().text_xs().text_color(brand::fox_orange()).child(notice))))
                    .child(self.channel_composer(company, false, &t!("ch.notes_composer"), theme, cx)),
            );
        // A task drafted or touched here sits at the right, as in a channel.
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .child(column)
            .children(self.chat_task_draft_panel(company, theme, cx))
            .children(self.attach_preview(theme, cx))
            .children(self.picture_view(theme, cx))
            .into_any_element()
    }

    /// Under a note or a skill's answer in notes: Pin (or Unpin) and Make a task. Probes
    /// `nt-pin-{key}` and `nt-task-{key}`.
    fn answer_actions(&self, answer: &Post, key: &str, pinned: &[String], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let is_pinned = pinned.contains(&answer.id);
        let id = answer.id.clone();
        let made = answer.clone();
        let link = |probe: String, label: String| action_chip(SharedString::from(probe), theme).child(label);
        let task = probed(
            format!("nt-task-{key}"),
            link(format!("nt-task-{key}"), t!("ch.make_task").to_string()).on_click(cx.listener(move |this, _, window, cx| this.task_from_note(&made, window, cx))),
        );
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(task)
            .child(probed(
                format!("nt-pin-{key}"),
                link(format!("nt-pin-{key}"), if is_pinned { t!("ch.unpin").to_string() } else { t!("ch.pin").to_string() }).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.update_company_ui(
                        |ui| {
                            if ui.pinned.contains(&id) {
                                ui.pinned.retain(|pin| *pin != id);
                            } else {
                                ui.pinned.insert(0, id);
                            }
                        },
                        cx,
                    );
                })),
            ))
            .into_any_element()
    }

    /// Make a task: the draft beside your notes, for you in the first project, its title the
    /// note's first line and what it is for the whole note. Once made, Loomfox notes it under
    /// the note, which shows it as a task card.
    pub(in crate::shell) fn task_from_note(&mut self, note: &Post, window: &mut Window, cx: &mut Context<Self>) {
        // A skill's answer: under the note it answers.
        let root = note.thread.clone().unwrap_or_else(|| note.id.clone());
        self.open_task_draft(crate::shell::organisms::chat_task_draft::DraftFrom::Note { root }, &note.text, None, None, window, cx);
    }

    /// Make this a task, for a bot's answer in channel `channel`: the draft beside the channel,
    /// for you in the channel's project (the first project when it has none), its title the
    /// answer's first line and what it is for the whole answer. Once made, Loomfox notes it in
    /// the answer's thread.
    pub(in crate::shell) fn task_from_answer(&mut self, channel: &str, answer: &Post, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(item) = company.channels.iter().find(|item| item.name == channel) else { return };
        let project = item.project.clone().filter(|id| company.projects.iter().any(|project| &project.id == id));
        let root = answer.thread.clone().unwrap_or_else(|| answer.id.clone());
        let from = crate::shell::organisms::chat_task_draft::DraftFrom::Answer { channel: channel.to_string(), root, answer: answer.id.clone() };
        self.open_task_draft(from, &answer.text, project, None, window, cx);
    }

    /// [`busy_line`] under the box it was posted from (the thread's, or the channel's).
    fn heads_up(&self, in_thread: bool, theme: &Theme) -> Option<AnyElement> {
        let (posted_in_thread, line) = self.ch.heads_up.clone()?;
        (posted_in_thread == in_thread)
            .then(|| probed(if in_thread { "ch-thread-heads-up" } else { "ch-heads-up" }, div().text_xs().text_color(theme.muted_foreground).child(line)))
    }

    /// The bots your mention woke, each as a row where its answer will come: "Starting up ·
    /// reading #channel" until its agent begins (the Waking state on the Chat elements board),
    /// then "Thinking · 12s" (Thinking), or, once its live session says what step it runs,
    /// "Working for 2m · running cargo test" with Stop (Working), and "Worked for 9s" once its
    /// turn ended without a post (its agent at its prompt); until it posts in the thread or its
    /// run ends. In a thread, only those reading it.
    fn waking_rows(&self, company: &CompanyView, channel: &str, thread: Option<&str>, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = loomfox_core::time::now_secs();
        let place = if thread.is_some() { t!("ch.the_thread").to_string() } else { format!("#{channel}") };
        let mut seen = BTreeSet::new();
        self.ch
            .reading
            .iter()
            .filter(|item| item.channel == channel && thread.is_none_or(|thread| item.thread == thread))
            .filter(|item| seen.insert(item.worker.clone()))
            .map(|item| {
                let fox = company.profile(&item.worker);
                let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| item.worker.clone());
                let face = crate::shell::molecules::foxes::fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 28.0);
                let key = format!("ch-waking-{}-{}", if thread.is_some() { "thread" } else { "main" }, item.worker);
                let run = item.session.as_ref().and_then(|id| company.home.runs.iter().find(|run| run.session.id == *id));
                let state = chat::waking(item.talking, item.since, run.and_then(|run| run.detail.as_deref()), now);
                let words = chat::waking_words(&state, &place);
                // Its run's trace, once its agent has done something it records.
                let dispatch = company.home.dispatches.iter().find(|run| run.n == item.n);
                let trace = dispatch.map(crate::shell::organisms::run_trace::trace_of).unwrap_or_default();
                // Its agent waits on a command request: it says so, with the request a click away,
                // under the steps that led to it.
                if let Some(run) = run.filter(|run| crate::shell::pages::task_page::waits_on_command(company, run))
                    && let Some(asked) = loomfox_core::approval::command::waiting_for(&company.home.approvals, &item.worker, &run.file, now)
                {
                    let n = asked.n;
                    let command = asked.access.as_ref().map(|ask| loomfox_core::approval::command::first_line(&ask.target)).unwrap_or_default();
                    let open = crate::shell::pages::approval_detail::link_text("ch-held-open", t!("dm.held_open"))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_approval_from_chat(n, cx)));
                    let held = div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.0))
                        .text_sm()
                        .child(div().text_color(theme.muted_foreground).child(t!("dm.held_cmd", command = command).into_owned()))
                        .child(probed(format!("{key}-held"), open));
                    let steps = dispatch.and_then(|dispatch| self.trace_view(company, dispatch, &crate::shell::organisms::run_trace::before_asked(trace), &key, theme, cx));
                    let line = div().flex().flex_col().gap(px(6.0)).children(steps).child(held).into_any_element();
                    return probed(key, chat::bot_row(face, name, line, theme));
                }
                // The trace and "Working for 3m · step 3 of 4" with Stop, or what its agent asks
                // you, in place of the one live line.
                let question = dispatch.and_then(|dispatch| self.question_card(company, dispatch, &trace, &format!("{key}-ask"), theme, cx));
                // Its turn over: never "Thinking" or "Working" again, trace or not.
                let worked = dispatch.is_some_and(|run| matches!(crate::shell::organisms::run_trace::turn_of(run), crate::data::Turn::Worked { .. }));
                if let Some(dispatch) = dispatch.filter(|_| !trace.is_empty() || worked || question.is_some()) {
                    let pill = self.context_pill(&trace, &key, theme);
                    let line = div()
                        .flex()
                        .flex_col()
                        .children(self.trace_view(company, dispatch, &trace, &key, theme, cx))
                        .children(question)
                        .children(self.turn_card(&trace, dispatch, &key, theme, cx));
                    return probed(key, chat::bot_row_with(face, name, pill, line, theme));
                }
                let line = match &state {
                    chat::Waking::Working(_, detail) => {
                        let stop = run.cloned();
                        chat::card(CardTone::Live, theme)
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(chat::spin(key.clone(), theme, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .gap_1()
                                    .text_sm()
                                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(chat::live_words(&key, words, crate::shell::organisms::ai::trace::live_text(), false, cx)))
                                    .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(format!("· {detail}"))),
                            )
                            .children(stop.map(|stop| {
                                self.co.esc_stops.borrow_mut().push(stop.file.clone());
                                crate::shell::molecules::chat::stop_with_esc(probed(
                                    format!("{key}-stop"),
                                    Button::new(SharedString::from(format!("{key}-stop")), t!("ch.stop").to_string())
                                        .variant(ButtonVariant::Outline)
                                        .size(ButtonSize::Xs)
                                        .rounded_full()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.stop_run(stop.clone(), cx);
                                            cx.notify();
                                        })),
                                ))
                            }))
                            .into_any_element()
                    },
                    chat::Waking::Thinking(_) => {
                        div().flex().items_center().text_sm().font_features(crate::tokens::fonts::numeric()).child(chat::live_line(&key, words, theme, cx)).into_any_element()
                    },
                    chat::Waking::Starting => div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(chat::spin(key.clone(), theme, cx))
                        .child(chat::live_words(&key, words, theme.muted_foreground, false, cx))
                        .into_any_element(),
                };
                probed(key, chat::bot_row(face, name, line, theme))
            })
            .collect()
    }

    /// Your posts on their way to `channel` (in `thread`, or the channel itself), each dimmed,
    /// with "Sending…" under it; "Not sent · Retry" once it failed. Retry sends that one again.
    fn pending_rows(&self, company: &CompanyView, channel: &str, thread: Option<&str>, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.ch
            .pending
            .iter()
            .filter(|pending| pending.company == company.path && pending.channel == channel && pending.thread.as_deref() == thread)
            .enumerate()
            .map(|(k, pending)| self.pending_row(company, pending, k, theme, cx))
            .collect()
    }

    /// This frame of a list's scroll (`key`: the channel, or the thread's channel and first
    /// post), from the posts it shows and, in `channel` (or its `thread`), your posts on their
    /// way and the bots woken there. `others`: anything else among the posts that comes and goes.
    /// Coming back to the bottom marks the channel read.
    #[allow(clippy::too_many_arguments)]
    fn list_frame(&self, scroll: &ChatScroll, key: &str, shown: &[&Post], channel: &str, thread: Option<&str>, others: usize, cx: &mut Context<Self>) -> Frame {
        use std::hash::{Hash, Hasher};
        let now = loomfox_core::time::now_secs();
        let mut rows = std::collections::hash_map::DefaultHasher::new();
        others.hash(&mut rows);
        for post in shown {
            post.id.hash(&mut rows);
        }
        let here = self.current_company().map(|company| company.path.clone()).unwrap_or_default();
        let pending: Vec<&Pending> =
            self.ch.pending.iter().filter(|pending| pending.company == here && pending.channel == channel && pending.thread.as_deref() == thread).collect();
        for pending in &pending {
            (pending.id, pending.failed).hash(&mut rows);
        }
        for item in self.ch.reading.iter().filter(|item| item.channel == channel && thread.is_none_or(|thread| item.thread == thread)) {
            item.worker.hash(&mut rows);
        }
        let newest_yours = pending.iter().any(|pending| !pending.failed) || shown.last().is_some_and(|post| post.by == GOD);
        // Your notes have no bar: what comes in there is a skill's answer to you.
        let mut arrivals: Vec<u64> = if channel == NOTES {
            Vec::new()
        } else {
            shown.iter().filter(|post| from_others(post)).filter_map(|post| loomfox_core::time::parse_rfc3339(&post.ts)).collect()
        };
        arrivals.sort_unstable();
        let page = if channel == NOTES { Page::Notes } else { Page::Channel(channel.to_string()) };
        let unread_key = crate::shell::templates::companies::unread_key(&page);
        let opened = if unread_key.as_ref() == Some(&self.ch.opened.0) { self.ch.opened.1 } else { now };
        let frame = scroll.frame(key, rows.finish(), newest_yours, &arrivals, opened, now);
        if frame.read {
            let shell = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = shell.update(cx, |this, _| this.mark_read(&[&page]));
            });
        }
        frame
    }

    /// The thin New line above the first message you haven't read. The list keeps where it is,
    /// to go to it.
    fn new_line(&self, scroll: &ChatScroll, probe: &str) -> AnyElement {
        probed(
            probe,
            div().w_full().on_children_prepainted(scroll.line_probe()).child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().h(px(1.0)).bg(brand::apricot()))
                    .child(div().flex_none().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(brand::apricot()).child(t!("ch.new").to_string())),
            ),
        )
    }

    /// Over the top of a list with messages you haven't read: "3 new messages since 09:40",
    /// which goes to the first of them, and Mark as read. Probes `{place}-new-bar` and
    /// `{place}-new-read`.
    fn new_messages_bar(&self, scroll: &ChatScroll, frame: Frame, page: Page, place: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let first = frame.first.filter(|_| frame.unread > 0)?;
        let now = loomfox_core::time::now_secs();
        let words = crate::shell::molecules::chat_scroll::new_messages_line(frame.unread, first, now, loomfox_core::time::local_offset(now));
        let (to_line, reader) = (scroll.clone(), scroll.clone());
        let hover = brand::ink().opacity(0.08);
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(30.0))
            .pl_3()
            .pr_1()
            .rounded_b_lg()
            .bg(brand::apricot())
            .text_color(brand::ink())
            .text_sm()
            .shadow_md()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(probed(
                        format!("{place}-new-bar"),
                        div()
                            .id(SharedString::from(format!("{place}-new-bar")))
                            .w_full()
                            .truncate()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .child(words)
                            .on_click(cx.listener(move |_, _, window, cx| {
                                cx.stop_propagation();
                                to_line.to_line(window);
                                cx.notify();
                            })),
                    )),
            )
            .child(probed(
                format!("{place}-new-read"),
                div()
                    .id(SharedString::from(format!("{place}-new-read")))
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(move |this| this.bg(hover))
                    .child(t!("ch.mark_read").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        reader.mark_read(loomfox_core::time::now_secs());
                        this.mark_read(&[&page]);
                        cx.notify();
                    })),
            ));
        Some(div().absolute().top_0().left_0().right_0().px_4().child(bar).into_any_element())
    }

    /// Up in a list's history: a round button at its bottom right that goes to the latest and
    /// reads it, with how many came meanwhile. Probes `{place}-jump-latest`.
    pub(in crate::shell) fn jump_to_latest(&self, scroll: &ChatScroll, frame: Frame, page: Option<Page>, place: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !frame.scrolled_up {
            return None;
        }
        let latest = scroll.clone();
        let count = (frame.unread > 0).then(|| {
            div()
                .absolute()
                .top(px(-6.0))
                .right(px(-6.0))
                .min_w(px(18.0))
                .h(px(18.0))
                .px_1()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(brand::apricot())
                .text_color(brand::ink())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(crate::shell::molecules::chat_scroll::count_words(frame.unread))
        });
        let button = div()
            .id(SharedString::from(format!("{place}-jump-latest")))
            .relative()
            .size(px(36.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(brand::panel_raised())
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .cursor_pointer()
            .text_color(theme.foreground)
            .hover(|this| this.bg(theme.accent))
            .child(icon(ARROW_DOWN).size(px(16.0)).text_color(theme.foreground))
            .children(count)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                latest.to_latest(loomfox_core::time::now_secs());
                if let Some(page) = &page {
                    this.mark_read(&[page]);
                }
                cx.notify();
            }));
        Some(div().absolute().bottom_3().right_5().child(probed(format!("{place}-jump-latest"), button)).into_any_element())
    }

    fn pending_row(&self, company: &CompanyView, pending: &Pending, k: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let base = if pending.thread.is_some() { "ch-thread-pending" } else { "ch-pending" };
        // The first keeps the plain probe names; later ones get their place in the list.
        let place = if k == 0 { base.to_string() } else { format!("{base}-{k}") };
        let id = pending.id;
        let status = if pending.failed {
            div()
                .flex()
                .gap_1()
                .text_xs()
                .text_color(Glyph::Failed.color(theme))
                .child(t!("ch.not_sent").to_string())
                .child(probed(
                    format!("{place}-retry"),
                    div()
                        .id(SharedString::from(format!("{place}-retry")))
                        .cursor_pointer()
                        .text_color(brand::apricot())
                        .hover(|this| this.underline())
                        .child(t!("ch.retry").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| this.retry_pending(id, cx))),
                ))
                .into_any_element()
        } else {
            div().text_xs().text_color(theme.muted_foreground).child(t!("ch.sending").to_string()).into_any_element()
        };
        probed(
            place,
            div()
                .flex()
                .items_start()
                .gap_3()
                .px_2()
                .py_1()
                .child(self.user_avatar(28.0, theme))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child({ let you = self.user_label(); if you == "You" { t!("common.you").into_owned() } else { you } }))
                                .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(t!("time.now").to_string())),
                        )
                        .child(div().text_sm().line_height(px(21.0)).opacity(0.55).child(self.chat_text(&format!("pending-{}", pending.id), &pending.text, Some(company), theme, cx)))
                        .child(div().mt_0p5().child(status)),
                ),
        )
    }

    /// For screenshots: `waking` bots (`id`, `id:thinking`, or `id:<dispatch run>`) woken in the open channel or
    /// thread, and your post `pending` on its way there (`!text`: failed). Nothing runs.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_chat_states(&mut self, waking: Option<&str>, pending: Option<&str>, cx: &mut Context<Self>) {
        let Some(channel) = self.shown_key() else { return };
        let thread = self.ch.thread.clone();
        let now = loomfox_core::time::now_secs();
        for (n, word) in waking.unwrap_or_default().split(',').filter(|word| !word.is_empty()).enumerate() {
            let (worker, state) = word.split_once(':').unwrap_or((word, ""));
            self.ch.reading.push(Reading {
                channel: channel.clone(),
                post: String::new(),
                thread: thread.clone().unwrap_or_default(),
                worker: worker.to_string(),
                // `id:7`: that bot on dispatch run 7, its live session read as it would be.
                n: state.parse().unwrap_or(900_000 + n as u32),
                since: now - 12,
                talking: state == "thinking",
                session: None,
                given: None,
            });
        }
        if let Some(text) = pending {
            let (failed, text) = match text.strip_prefix('!') {
                Some(text) => (true, text),
                None => (false, text),
            };
            self.ch.pending_seq += 1;
            let company = self.current_company().map(|company| company.path.clone()).unwrap_or_default();
            self.ch.pending.push(Pending { id: self.ch.pending_seq, channel, thread: thread.clone(), text: text.to_string(), failed, queued: false, company });
        }
        if thread.is_some() { &self.ch.thread_scroll } else { &self.ch.scroll }.yours();
        // A bot on a real run (`id:7`) gets its run's start and live session from the next read.
        self.tick_while_live(cx);
        self.load_channel(cx);
        cx.notify();
    }

    /// For screenshots: opens post `id`'s thread beside the open channel.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_thread(&mut self, id: String, cx: &mut Context<Self>) {
        self.ch.panel = None;
        self.ch.thread = Some(id);
        self.ch.task_draft = None;
        cx.notify();
    }

    /// For screenshots: the channel's side panel closed and its stream at the bottom.
    #[cfg(feature = "screenshot")]
    pub(crate) fn screenshot_chat_bottom(&mut self, cx: &mut Context<Self>) {
        self.ch.panel = None;
        self.ch.scroll.handle.scroll_to_bottom();
        cx.notify();
    }

    /// Sends the post `id` that failed again, from where it was written. Whatever you have
    /// typed since stays in the box.
    fn retry_pending(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.ch.sending {
            return;
        }
        let Some(ix) = self.ch.pending.iter().position(|pending| pending.id == id && pending.failed) else { return };
        let pending = self.ch.pending.remove(ix);
        let input = if pending.thread.is_some() { self.ch.reply.clone() } else { self.ch.composer.clone() };
        let draft = input.read(cx).text();
        self.post_text_in(pending.company, pending.channel, pending.text, pending.thread, Some(input.clone()), cx);
        if !draft.is_empty() {
            input.update(cx, |input, cx| input.prefill(&draft, cx));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn post_row(
        &self,
        company: &CompanyView,
        post: &Post,
        ix: usize,
        open: bool,
        owners: &std::collections::HashMap<String, String>,
        footer: Option<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let when = loomfox_core::time::parse_rfc3339(&post.ts).unwrap_or(0);
        if post.by == channel::LOOMFOX {
            // A note asking your OK for bots to work in the channel's folder: a card with Allow,
            // until each of them has it; then the note, marked Allowed.
            let ask = post.needs_ok.as_ref();
            let channel = self.ch.data.as_ref().map(|data| data.name.as_str()).unwrap_or_default();
            let granted = ask.is_some_and(|ask| ask.bots.iter().all(|bot| company.allows_in(bot, channel)));
            if let Some(ask) = ask.filter(|_| !granted) {
                let note = post.clone();
                // The same words as the one-click Allow elsewhere ("Let Nadia work in
                // #contribution's folder"), and what Allow grants: these bots, in this folder.
                let names: Vec<String> = ask.bots.iter().map(|bot| company.profile(bot).map(|fox| fox.name.clone()).unwrap_or_else(|| bot.clone())).collect();
                let place = self.ch.data.as_ref().map(|data| format!("#{}", data.name)).unwrap_or_else(|| t!("ch.this_channel").to_string());
                let title = loomfox_core::approval::folder_card_title(&names, &place);
                let scope_words = format!(
                    "{}",
                    t!("ch.allow_scope", names = loomfox_core::approval::join_names(&names), place = place)
                );
                return probed(
                    format!("ch-allow-card-{ix}"),
                    div().w_full().min_w_0().pl(px(40.0)).child(
                        chat::card(CardTone::Attention, theme)
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_sm().child(selectable_text::text(&self.ch.select, format!("post-{}", post.id), StyledText::new(SharedString::from(title)))))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(scope_words),
                                    )
                                    .child(probed(
                                        format!("ch-allow-{ix}"),
                                        Button::new(SharedString::from(format!("ch-allow-{ix}")), t!("ch.allow").to_string())
                                            .variant(ButtonVariant::Default)
                                            .size(ButtonSize::Sm)
                                            .rounded_full()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.allow_bots(note.clone(), cx);
                                            })),
                                    )),
                            ),
                    ),
                )
                .into_any_element();
            }
            // Bots the post called couldn't be woken: why, in the error colour, and Try again on
            // the newest post of its thread.
            if let Some(ask) = &post.not_woken {
                let thread = post.thread.as_deref().unwrap_or(&post.id);
                let later: Vec<&Post> = self.ch.data.as_ref().map_or_else(Vec::new, |data| {
                    data.posts.iter().skip_while(|each| each.id != post.id).skip(1).filter(|each| each.thread.as_deref() == Some(thread)).collect()
                });
                let reading: Vec<&str> = self.ch.reading.iter().filter(|item| item.channel == channel && item.post == ask.post).map(|item| item.worker.as_str()).collect();
                let offered = offers_try_again(post, &later, &reading) && !self.ch.retrying.contains(&post.id);
                let retry = offered.then(|| {
                    let note = post.clone();
                    probed(
                        format!("ch-retry-{ix}"),
                        Button::new(SharedString::from(format!("ch-retry-{ix}")), t!("ch.try_again").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.retry_bots(note.clone(), cx);
                            })),
                    )
                });
                return probed(
                    format!("ch-not-woken-{ix}"),
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(40.0))
                        .text_sm()
                        .text_color(theme.destructive)
                        .child(div().flex_1().min_w_0().child(selectable_text::text(
                            &self.ch.select,
                            format!("post-{}", post.id),
                            StyledText::new(SharedString::from(format!("{} · {}", post.text, clock(when)))),
                        )))
                        .children(retry),
                )
                .into_any_element();
            }
            let allow = granted.then(|| div().flex_none().child(t!("ch.allowed").to_string()));
            return div()
                .flex()
                .items_center()
                .gap_2()
                .pl(px(40.0))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(div().flex_none().size(px(6.0)).rounded_full().bg(theme.muted_foreground))
                .child(div().flex_1().min_w_0().child(selectable_text::text(
                    &self.ch.select,
                    format!("post-{}", post.id),
                    StyledText::new(SharedString::from(format!("{} · {}", post.text, clock(when)))),
                )))
                .children(allow)
                .into_any_element();
        }
        let you = post.by == GOD;
        let fox = company.profile(&post.by);
        let name = if you && post.origin.is_some() {
            // Yours from the command line, kept by the session host: said where it came from.
            t!("common.you_from_terminal").into_owned()
        } else if you {
            { let you = self.user_label(); if you == "You" { t!("common.you").into_owned() } else { you } }
        } else {
            // Resolved by `channel::posts` from trusted state only.
            post.by_name.clone()
        };
        let face = if you { self.user_avatar(28.0, theme) } else { crate::shell::molecules::foxes::fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 28.0) };
        // A bot's face and name open its page; the rest of the row opens the thread.
        let face = self.bot_link(format!("ch-face-{ix}"), &post.by, crate::shell::molecules::foxes::LinkLook::Face, face, cx);
        let arrived = changes::arrived(&self.post_scope(company), &post.id, changes::paced(motion::ENTER * 2)).is_some();
        let no_made = std::collections::HashMap::new();
        let made = self.ch.data.as_ref().map_or(&no_made, |data| &data.made);
        let mut cards: Vec<AnyElement> = post_task_ids(post, made)
            .into_iter()
            .filter(|id| owners.get(id).is_none_or(|owner| *owner == post.id))
            .filter_map(|id| task_row(company, &id).map(|row| (id, row)))
            .enumerate()
            .map(|(k, (id, row))| self.post_task_card(company, row, &id, &format!("{ix}-{k}"), theme, cx))
            .collect();
        // A bot's action block: shown as a card to press, never run from the post.
        let (shown_text, block) = if post.by == GOD { (post.text.clone(), None) } else { loomfox_core::chat_actions::split(&post.text) };
        let channel_name = self.ch.data.as_ref().map(|data| data.name.clone()).unwrap_or_default();
        // Read with the posts (`ChannelData::acted`), never while drawing.
        if let (Some(_), Some(data)) = (block, self.ch.data.as_ref()) && let Some(acted) = data.acted.get(&post.id) {
            let place = crate::shell::organisms::chat_actions::Place::channel(company.path.clone(), &post.by, &channel_name);
            cards.extend(self.acted_card(&format!("ch-acted-{ix}"), place, &post.id, acted, &data.ledger, theme, cx));
        }
        let data = self.ch.data.as_ref();
        let session = post.run.and_then(|run| data.and_then(|data| data.session(run)));
        // The files it names that are there; a click shows one in its folder.
        let named: Vec<&std::path::PathBuf> = data.and_then(|data| data.files.get(&post.id)).into_iter().flatten().collect();
        // Pictures show as pictures; a click opens one large (see `picture_view`).
        let pictures: Vec<AnyElement> = named
            .iter()
            .filter(|path| is_image(path))
            .enumerate()
            .map(|(k, path)| {
                let post_id = post.id.clone();
                let shown = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                probed(
                    format!("ch-picture-{ix}-{k}"),
                    div()
                        .id(SharedString::from(format!("ch-picture-{ix}-{k}")))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .w(px(160.0))
                        .cursor_pointer()
                        .child(
                            div()
                                .w(px(160.0))
                                .h(px(120.0))
                                .rounded_lg()
                                .overflow_hidden()
                                .border_1()
                                .border_color(theme.border)
                                .bg(brand::panel_raised())
                                .hover(|this| this.border_color(theme.muted_foreground))
                                .child(gpui::img((*path).clone()).size_full().object_fit(gpui::ObjectFit::Cover)),
                        )
                        .child(div().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).truncate().child(shown))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.ch.viewing = Some((post_id.clone(), k));
                            window.focus(&this.ch.viewing_focus, cx);
                            cx.notify();
                        })),
                )
            })
            .collect();
        let chips: Vec<AnyElement> = named
            .iter()
            .filter(|path| !is_image(path))
            .enumerate()
            .map(|(k, path)| {
                let shown = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let path = (*path).clone();
                probed(
                    format!("ch-file-{ix}-{k}"),
                    div()
                        .id(SharedString::from(format!("ch-file-{ix}-{k}")))
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(brand::panel_raised())
                        .text_xs()
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(shown)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            crate::shell::organisms::projects::reveal(&path);
                        })),
                )
            })
            .collect();
        let id = post.id.clone();
        let root = post.thread.clone().unwrap_or_else(|| id.clone());
        // A bot's run still going after it posted: its trace under its newest post of the run
        // (until then the woken row shows it; once it ends, its summary does).
        // A bot's run shows its trace under its newest post of the run: open while it works,
        // folded once it ended (until it posts, the woken row shows it). A run that posted
        // nothing has its summary card instead.
        let trace_run = post
            .run
            .filter(|_| !you)
            .filter(|n| !self.ch.reading.iter().any(|item| item.n == *n))
            .filter(|n| data.and_then(|data| data.posts.iter().rev().find(|other| other.run == Some(*n))).is_some_and(|newest| newest.id == post.id))
            .and_then(|n| company.home.dispatches.iter().find(|run| run.n == n));
        let trace = trace_run.map(crate::shell::organisms::run_trace::trace_of).unwrap_or_default();
        let trace_key = format!("ch-trace-post-{}", post.id);
        let ended = trace_run.and_then(|run| company.home.channel_runs.iter().find(|ended| ended.n == run.n)).filter(|_| trace_run.is_some_and(|run| !run.live));
        let pill = trace_run.and_then(|_| self.context_pill(&trace, &trace_key, theme));
        let failed = ended.filter(|run| run.failed()).map(|_| {
            crate::shell::molecules::task_state::glyph_badge(crate::shell::atoms::glyphs::Glyph::Failed, crate::shell::atoms::glyphs::Glyph::Failed.label(), format!("{trace_key}-failed"), theme, cx)
        });
        // Its run folded to one line over the answer (Stop on it while it works, unless a task
        // card in the channel already has it); its commits as checkpoint rows under it.
        // What Copy gives: the answer, every step of its turn, and a status line for a bug report.
        let copied = trace_run.map(|run| {
            let line = crate::shell::organisms::ai::channel::answer_line(run, &trace, Some(when), loomfox_core::time::now_secs());
            crate::shell::organisms::ai::model::turn_copy(&trace, line.turn, &post.text, &answer_status(&post.by_name, run, &trace, session, ended, line.state))
        });
        let run_line: Vec<AnyElement> = match trace_run {
            Some(run) => self.answer_trace(company, run, &trace, Some(when), !task_card_shows(company, run, owners), copied.as_ref(), &trace_key, theme, cx),
            // An earlier answer of a run that has posted since, or works again: what it changed.
            None => post
                .run
                .filter(|_| !you)
                .and_then(|n| company.home.dispatches.iter().find(|run| run.n == n))
                .map(|run| {
                    let posts = data.map(|data| data.posts.as_slice()).unwrap_or_default();
                    let later: Vec<u64> = posts.iter().skip_while(|other| other.id != post.id).skip(1).filter(|other| other.run == post.run).filter_map(|other| loomfox_core::time::parse_rfc3339(&other.ts)).collect();
                    let files = crate::shell::organisms::run_trace::changed_by(run, when, &later);
                    let worktree = run.session.as_ref().and_then(|session| session.worktree.clone());
                    self.changed_rows(&files, worktree.as_deref(), false, &trace_key, theme, cx)
                })
                .unwrap_or_default(),
        };
        let place = self.ch.data.as_ref().and_then(|data| company.channels.iter().find(|channel| channel.name == data.name)).map(|channel| {
            let project = channel.project.as_deref().and_then(|id| company.projects.iter().find(|project| project.id == id)).map(|project| project.name.clone());
            (channel.name.clone(), project.unwrap_or_else(|| format!("#{}", channel.name)))
        });
        let checkpoints: Vec<AnyElement> = trace_run
            .zip(place.as_ref())
            .map(|(run, (channel, project))| self.answer_checkpoints(company, run, &trace, channel, project, &trace_key, cx))
            .unwrap_or_default();
        let group = SharedString::from(format!("ch-post-{}", post.id));
        // On hover: Copy, and how its whole run went once it ended ("Run 3 total · 14m · 41k
        // tokens · $0.62"); the line over the answer has its own turn's time.
        let copy = (!you).then(|| {
            div()
                .mt_1()
                .flex()
                .items_center()
                .gap_2()
                .invisible()
                .group_hover(group.clone(), |this| this.visible())
                .child(match copied.clone() {
                    // Keyed by where it's drawn too: the same post shows in its thread.
                    Some(copied) => self.post_copy_menu(&format!("{trace_key}-at{ix}"), &post.text, copied, theme, cx),
                    None => self.post_copy(&trace_key, &post.text, theme, cx),
                })
                .children(ended.map(|run| {
                    div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(crate::shell::organisms::chat_cards::run_total_line(run))
                }))
        });
        // Yours: the board's end-aligned bubble, what it carries under it, and who it went to.
        let row = if you {
            let sent = post.lead.as_ref().map(|lead| {
                let lead = company.profile(lead).map(|fox| fox.name.clone()).unwrap_or_else(|| lead.clone());
                t!("ch.hands_out", name = lead).into_owned()
            });
            let sent = sent.or_else(|| {
                post.to_all.then(|| {
                    let names: Vec<String> = post.mentions.iter().map(|id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone())).collect();
                    // Bots that answered in its thread, or are reading it now.
                    let mut answering: BTreeSet<&str> = data
                        .map(|data| data.posts.iter().filter(|reply| reply.thread.as_deref() == Some(post.id.as_str()) && company.profile(&reply.by).is_some()).map(|reply| reply.by.as_str()).collect())
                        .unwrap_or_default();
                    answering.extend(self.ch.reading.iter().filter(|item| item.thread == post.id).map(|item| item.worker.as_str()));
                    match answering.len() {
                        0 => t!("ch.sent_to", names = and_list(&names)).into_owned(),
                        n => t!("ch.sent_to_n", names = and_list(&names), n = n).into_owned(),
                    }
                })
            });
            let line = sent.map(|words| {
                let mark = icon(crate::tokens::icons::CHECK).size(px(12.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element();
                probed(format!("ch-sent-{ix}"), crate::shell::organisms::ai::trace::delivery_line(mark, words, gpui::rgb(0x8E8D91).into()))
            });
            let text = div().child(self.chat_text(&format!("post-{}", post.id), &shown_text, Some(company), theme, cx)).into_any_element();
            div()
                .id(("ch-post", ix))
                .group(group.clone())
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.0))
                .px_2()
                .py_1()
                .rounded_md()
                .when(open, |this| this.bg(brand::panel_raised()))
                .child(crate::shell::organisms::ai::trace::bubble(text, None))
                .when(!pictures.is_empty(), |this| this.child(div().flex().flex_wrap().justify_end().gap_2().children(pictures)))
                .when(!chips.is_empty(), |this| this.child(div().flex().flex_wrap().justify_end().gap_2().children(chips)))
                .children(cards)
                .children(line)
                .children(footer)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ch.thread = Some(root.clone());
                    this.ch.task_draft = None;
                    cx.notify();
                }))
        } else {
            div()
                .id(("ch-post", ix))
                .group(group.clone())
                .flex()
                .items_start()
                .gap_3()
                .px_2()
                .py_1()
                .rounded_md()
                .when(open, |this| this.bg(brand::panel_raised()))
                .child(face)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(self.bot_link(format!("ch-name-{ix}"), &post.by, crate::shell::molecules::foxes::LinkLook::Name, div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name), cx))
                                .when(!you, |this| {
                                    this.child(div().text_xs().px_1().rounded_sm().border_1().border_color(theme.border).text_color(theme.muted_foreground).child("AI"))
                                })
                                .children(session.map(|n| div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(t!("ch.session_n", n = n).into_owned())))
                                .child(div().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(clock(when)))
                                .children(pill)
                                .children(failed),
                        )
                        .when(!run_line.is_empty(), |this| this.child(div().mt_1().mb_1().flex().flex_col().children(run_line)))
                        // Markdown, fenced code with Copy, and @mentions, task ids and links that open.
                        .child(div().text_sm().line_height(px(21.0)).child(self.chat_text(&format!("post-{}", post.id), &shown_text, Some(company), theme, cx)))
                        .when(!checkpoints.is_empty(), |this| this.child(div().mt_2().flex().flex_col().gap_1().children(checkpoints)))
                        .when(!pictures.is_empty(), |this| this.child(div().mt_2().flex().flex_wrap().gap_2().children(pictures)))
                        .when(!chips.is_empty(), |this| this.child(div().mt_2().flex().flex_wrap().gap_2().children(chips)))
                        .children(cards)
                        .children(self.ask_box(company, post, ix, theme, cx))
                        // Named nobody: it went to the lead (see `channel::lead`).
                        .when_some(post.lead.as_ref(), |this, lead| {
                            let lead = company.profile(lead).map(|fox| fox.name.clone()).unwrap_or_else(|| lead.clone());
                            this.child(probed(format!("ch-lead-{ix}"), relay_line(&self.ch.select, &format!("lead-{}", post.id), t!("ch.hands_out", name = lead).into_owned(), arrived, theme, cx)))
                        })
                        // Named nobody: it went to every bot in the channel.
                        .when(post.to_all, |this| {
                            let names: Vec<String> = post.mentions.iter().map(|id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone())).collect();
                            this.child(probed(format!("ch-all-{ix}"), relay_line(&self.ch.select, &format!("sent-{}", post.id), t!("ch.sent_to", names = and_list(&names)).into_owned(), arrived, theme, cx)))
                        })
                        .children(copy)
                        .children(footer),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ch.thread = Some(root.clone());
                    this.ch.task_draft = None;
                    cx.notify();
                }))
        };
        // Its entrance is played around it by its list (`arrive`, `list_motion`), with no element
        // id of its own: one here would make the row another element once it ended, and a press
        // held across that moment would be lost.
        row.into_any_element()
    }

    /// A task a post names: its id, title, bot and branch, its status, and Open task. Under it,
    /// while an agent works on it, how long and what it is doing, with Stop; once it is in
    /// review or done, what it changed and cost, with Diff (its changes on its page).
    fn post_task_card(&self, company: &CompanyView, row: &WorktreeRow, id: &str, key: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(task) = row.task.as_ref() else { return div().into_any_element() };
        let now = loomfox_core::time::now_secs();
        let who = match row.fox.as_deref() {
            Some(fox) => company.fox_name(fox),
            None => t!("ch.no_bot_yet").to_string(),
        };
        let started = self.ch.data.as_ref().and_then(|data| data.started.get(id)).map(|at| loomfox_core::time::ago(*at, now));
        // Started only while it is on: not once it is in review or done.
        let started = started.filter(|_| task.status == loomfox_core::task::TaskStatus::Doing);
        let line = card_line(who, started);
        let open = id.to_string();
        let project = company.projects.get(row.project).map(|project| project.id.as_str());
        let run = company
            .home
            .runs
            .iter()
            .find(|run| run.task_key.as_deref() == Some(task.key.as_str()) && Some(run.project.as_str()) == project)
            // "Working for" only while the badge beside it says it works.
            .filter(|_| {
                use crate::shell::pages::task_page::{LiveShown, live_shown};
                live_shown(&crate::shell::organisms::home_work::row_state(company, task, now)) == LiveShown::Working
            });
        let small = |text: String| div().flex_1().min_w_0().truncate().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(text);
        let live = run.map(|run| {
            let mut words = t!("ch.working_for", time = crate::shell::templates::companies::elapsed(run.turn_started(), now)).into_owned();
            if let Some(detail) = run.said() {
                words.push_str(&format!(" · {detail}"));
            }
            let stop = run.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(chat::spin(format!("ch-task-live-{key}"), theme, cx))
                .child(small(words))
                .child(probed(
                    format!("ch-task-stop-{key}"),
                    Button::new(SharedString::from(format!("ch-task-stop-{key}")), t!("ch.stop").to_string())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.stop_run(stop.clone(), cx);
                            cx.notify();
                        })),
                ))
        });
        let finished = self.ch.data.as_ref().and_then(|data| data.finished.get(id)).filter(|_| run.is_none());
        // In review or done: what it changed and cost, in place of who.
        let line = finished.and_then(finished_words).unwrap_or(line);
        // Failed: what broke, in one line, under a red frame.
        let state = crate::shell::organisms::home_work::row_state(company, task, now);
        let broke = match &state {
            loomfox_core::task_state::TaskState::Failed { why, .. } => Some(why.trim().to_string()),
            _ => None,
        };
        let top = div()
            .flex()
            .items_center()
            .gap_3()
            .child(probed(
                format!("ch-task-id-{key}"),
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.muted_foreground)
                    .child(icon(SQUARE_CHECK).size(px(15.0)).text_color(theme.muted_foreground))
                    .child(crate::shell::atoms::task_key::task_key(id.to_string(), px(13.5))),
            ))
            .child(chat::card_text(
                selectable_text::text(&self.ch.select, format!("card-{key}"), StyledText::new(SharedString::from(task.title.clone()))),
                (!line.is_empty()).then(|| {
                    selectable_text::text(&self.ch.select, format!("card-line-{key}"), StyledText::new(SharedString::from(line))).into_any_element()
                }),
                theme,
            ))
            .child(task_badge(company, task, format!("ch-task-{key}"), theme, cx))
            .child(probed(
                format!("ch-task-open-{key}"),
                Button::new(SharedString::from(format!("ch-task-open-{key}")), t!("ch.open_task").to_string())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_task_id(&open, window, cx);
                    })),
            ));
        let failed = broke.as_ref().map(|why| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(chat::round_mark("×", brand::failed()))
                .child(small(if why.is_empty() { crate::shell::atoms::glyphs::Glyph::Failed.label().to_string() } else { why.clone() }))
        });
        let under = live.or(failed);
        let tone = if broke.is_some() { CardTone::Failed } else { CardTone::Plain };
        probed(
            format!("ch-task-{key}"),
            chat::card(tone, theme)
                .flex()
                .flex_col()
                .gap_2()
                .child(top)
                .when_some(under, |this, under| this.child(div().pt_2().border_t_1().border_color(theme.border).child(under))),
        )
    }

    /// Under a bot's post that asks you something, while it waits in Needs you and you haven't
    /// answered in its thread: "Fern asks", its choices as buttons and Reply…, and that it is in
    /// Needs you (with the task it holds up). A choice is posted as your reply in the thread,
    /// which also answers the question; Reply… opens the thread's box, where yours does too.
    fn ask_box(&self, company: &CompanyView, post: &Post, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Page::Channel(name) = &self.co.page else { return None };
        let item = company.channels.iter().find(|item| item.name == *name)?;
        let mail = channel::asked_mail(&company.home.mail, item, post)?;
        let posts: &[Post] = self.ch.data.as_ref().filter(|data| data.name == *name).map(|data| data.posts.as_slice()).unwrap_or(&[]);
        let root = post.thread.clone().unwrap_or_else(|| post.id.clone());
        let answered = posts
            .iter()
            .skip_while(|other| other.id != post.id)
            .skip(1)
            .any(|other| other.by == GOD && other.thread.as_deref() == Some(root.as_str()));
        if answered {
            return None;
        }
        // The task it holds up: one the question names, else the first its thread names.
        let task = mail.task.clone().or_else(|| {
            channel::task_ids(&post.text)
                .into_iter()
                .chain(
                    posts
                        .iter()
                        .filter(|other| other.id == root || other.thread.as_deref() == Some(root.as_str()))
                        .flat_map(|other| channel::task_ids(&other.text)),
                )
                .find(|id| task_row(company, id).is_some())
        });
        let mut buttons: Vec<AnyElement> = post
            .choices
            .iter()
            .enumerate()
            .map(|(n, choice)| {
                let (key, text, root) = (name.clone(), choice.clone(), root.clone());
                probed(
                    format!("ch-ask-choice-{ix}-{n}"),
                    Button::new(SharedString::from(format!("ch-ask-choice-{ix}-{n}")), choice.clone())
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.post_text(key.clone(), text.clone(), Some(root.clone()), None, cx);
                        })),
                )
                .into_any_element()
            })
            .collect();
        buttons.push(
            probed(
                format!("ch-ask-reply-{ix}"),
                Button::new(SharedString::from(format!("ch-ask-reply-{ix}")), t!("ch.reply_dots").to_string())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ch.thread = Some(root.clone());
                    this.ch.task_draft = None;
                        this.direct.side = None;
                        let handle = this.ch.reply.focus_handle(cx);
                        window.focus(&handle, cx);
                        cx.notify();
                    })),
            )
            .into_any_element(),
        );
        let waits = task.map(|task| t!("ch.waiting_on", task = task).into_owned());
        // One card: the choices to answer in place, Reply… for anything else, and the Needs you
        // pill (it waits there too).
        Some(probed(
            format!("ch-ask-box-{ix}"),
            chat::card(CardTone::Attention, theme)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(div().flex_1().min_w_0().flex().flex_wrap().gap_2().children(buttons))
                        .child(crate::shell::molecules::task_state::glyph_badge(
                            crate::shell::atoms::glyphs::Glyph::NeedsYou,
                            crate::shell::atoms::glyphs::Glyph::NeedsYou.label(),
                            format!("ch-ask-{ix}"),
                            theme,
                            cx,
                        )),
                )
                .children(waits.map(|waits| div().text_xs().text_color(theme.muted_foreground).child(waits)))
                .into_any_element(),
        ))
    }

    /// What the open channel's posts are noted under, for which of them just came.
    fn post_scope(&self, company: &CompanyView) -> String {
        format!("posts-{}-{}", company.path.display(), self.ch.data.as_ref().map(|data| data.name.as_str()).unwrap_or(""))
    }

    #[allow(clippy::too_many_arguments)]
    fn thread_panel(
        &self,
        company: &CompanyView,
        item: &Channel,
        first: &Post,
        replies: &[&Post],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let no_made = std::collections::HashMap::new();
        let made = self.ch.data.as_ref().map_or(&no_made, |data| &data.made);
        let owners = card_owners(std::iter::once(first).chain(replies.iter().copied()), made);
        let shown: Vec<&Post> = std::iter::once(first).chain(replies.iter().copied()).collect();
        let scroll = &self.ch.thread_scroll;
        let frame = self.list_frame(scroll, &format!("{}/{}", item.name, first.id), &shown, &item.name, Some(&first.id), 0, cx);
        // The New line, above the first of others' posts you haven't read.
        let mut line = frame.line.filter(|_| frame.unread > 0);
        let mut new_line = |post: &Post, rows: &mut Vec<AnyElement>| {
            let when = loomfox_core::time::parse_rfc3339(&post.ts).unwrap_or(0);
            if line.is_some_and(|since| when > since && from_others(post)) {
                line = None;
                rows.push(self.new_line(scroll, "ch-thread-new-line"));
            }
        };
        let mut rows = Vec::new();
        let mut posted: Vec<(usize, String, Entry)> = Vec::new();
        new_line(first, &mut rows);
        posted.push((rows.len(), first.id.clone(), arrival_of(first)));
        rows.push(self.post_row(company, first, 10_000, false, &owners, None, theme, cx));
        if !replies.is_empty() {
            rows.push(day_divider(&if replies.len() == 1 { t!("ch.reply_one").to_string() } else { t!("ch.replies", n = replies.len()).into_owned() }, theme));
        }
        for (n, reply) in replies.iter().enumerate() {
            new_line(reply, &mut rows);
            posted.push((rows.len(), reply.id.clone(), arrival_of(reply)));
            rows.push(self.post_row(company, reply, 10_001 + n, false, &owners, None, theme, cx));
        }
        let waking = self.waking_rows(company, &item.name, Some(&first.id), theme, cx);
        arrive::play_in(&thread_list(&company.path, &item.name, &first.id), &mut rows, &posted, !waking.is_empty(), cx);
        rows.extend(self.pending_rows(company, &item.name, Some(&first.id), theme, cx));
        rows.extend(waking);
        rows.extend(self.answer_chips(company, &item.name, &first.id, replies, cx));
        let width = self.projects.state.view.thread_width.unwrap_or(crate::ui_state::THREAD_WIDTH);
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("ch.thread").to_string()))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(format!("# {}", item.name))),
                    )
                    .child(probed(
                        "ch-thread-close",
                        div()
                            .id("ch-thread-close")
                            .px_1()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.text_color(theme.foreground))
                            .child("×")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ch.thread = None;
                                cx.notify();
                            })),
                    )),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(ScrollArea::new("ch-thread-scroll").track_scroll(&scroll.handle).flex_1().min_h_0().child(selectable_text::area(
                        &self.ch.select,
                        "ch-thread",
                        div().flex().flex_col().gap_3().px_3().py_3().children(rows),
                        cx,
                    )))
                    .children(self.new_messages_bar(scroll, frame, Page::Channel(item.name.clone()), "ch-thread", cx))
                    .children(self.jump_to_latest(scroll, frame, Some(Page::Channel(item.name.clone())), "ch-thread", theme, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(self.heads_up(true, theme))
                    .child(self.channel_composer(company, true, &t!("ch.ph_reply"), theme, cx)),
            )
            // Last, so the header and stream don't cover the left-edge handle: drag to widen, double click for the default.
            .child(
                div()
                    .id("ch-thread-resize")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-1.0))
                    .w(px(8.0))
                    .cursor_col_resize()
                    .hover(|style| style.bg(theme.accent))
                    .on_drag(DraggedThreadEdge, |edge, _, _, cx| cx.new(|_| edge.clone()))
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        if event.click_count() >= 2 && this.projects.state.view.thread_width.take().is_some() {
                            this.projects.state.save();
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    /// The `/` picker over a box whose text starts `/word`: your skills whose names start with
    /// it (picking one fills the box with `/name `), then, in a bot's chat, its `agent`'s own
    /// commands (its name and caps), each with the agent's name; or "No skill by that name".
    /// `place` keeps two boxes on one screen apart (a channel's and the DM beside it).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn skills_picker(
        &self,
        company: &CompanyView,
        input: &Entity<TextInput>,
        text: &str,
        place: &str,
        agent: Option<(String, &'static loomfox_core::agents::Caps)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        text.strip_prefix('/').filter(|word| !word.contains(char::is_whitespace)).map(|word| {
            let skills: Vec<&(String, String)> = self.ch.skills.iter().filter(|(name, _)| name.starts_with(word)).take(8).collect();
            // The bot's agent's own commands after your skills, a name of yours left out.
            let commands: Vec<(&'static str, &'static str)> = agent
                .as_ref()
                .map(|(_, caps)| caps.commands.iter().copied().filter(|(name, _)| name.starts_with(word) && !self.ch.skills.iter().any(|(skill, _)| skill == name)).take(8).collect())
                .unwrap_or_default();
            let agent_name = agent.as_ref().map(|(name, _)| name.clone()).unwrap_or_default();
            let command_rows = commands.into_iter().enumerate().map(|(ix, (name, description))| {
                let input = input.clone();
                probed(
                    format!("{place}-command-{ix}"),
                    div()
                        .id((SharedString::from(format!("{place}-command")), ix))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(div().flex_none().text_sm().font_family(crate::tokens::fonts::SANS).child(format!("/{name}")))
                        .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).truncate().child(description))
                        .child(div().flex_none().text_xs().text_color(theme.muted_foreground).font_family(crate::tokens::fonts::SANS).child(agent_name.clone()))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            input.update(cx, |input, cx| input.set_text(format!("/{name} "), window, cx));
                            let handle = input.focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
            });
            let command_rows: Vec<AnyElement> = command_rows.collect();
            let rows = skills.into_iter().enumerate().map(|(ix, (name, description))| {
                let input = input.clone();
                let name = name.clone();
                probed(
                    format!("{place}-skill-{ix}"),
                    div()
                        .id((SharedString::from(format!("{place}-skill")), ix))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(div().text_sm().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(format!("/{name}")))
                        .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(description.clone()))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            input.update(cx, |input, cx| input.set_text(format!("/{name} "), window, cx));
                            let handle = input.focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
            });
            let mut rows: Vec<AnyElement> = rows.collect();
            rows.extend(command_rows);
            let folder = company.globe.join("skills");
            let shown = match loomfox_core::platform::home().map(std::path::PathBuf::from) {
                Some(home) if folder.starts_with(&home) => format!("~/{}", folder.strip_prefix(&home).unwrap_or(&folder).display()),
                _ => folder.display().to_string(),
            };
            probed(
                format!("{place}-skills"),
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .w(px(420.0))
                    .max_w_full()
                    .when(rows.is_empty(), |this| {
                        this.child(div().px_2().py_1().text_sm().text_color(theme.muted_foreground).child(t!("ch.no_skill_name").to_string()))
                    })
                    .children(rows)
                    .child(div().px_2().pt_1().text_xs().text_color(theme.muted_foreground).child(t!("ch.skills_in", place = shown).into_owned())),
            )
            .into_any_element()
        })
    }

    /// The box you write in, with the @ picker above it while an @word is being typed.
    fn channel_composer(&self, company: &CompanyView, in_thread: bool, placeholder: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let notes = self.shown_key().as_deref() == Some(NOTES);
        let input = if in_thread { self.ch.reply.clone() } else { self.ch.composer.clone() };
        input.update(cx, |input, cx| input.set_placeholder(placeholder.to_string(), cx));
        let text = input.read(cx).text().to_string();
        let place = if in_thread { "ch-thread" } else { "ch" };
        // @-mentions in the box are tinted as in a post, the one being typed too.
        let known: Vec<String> = company.profiles.iter().flat_map(|fox| [fox.id.clone(), fox.name.clone()]).collect();
        let mut marks = mention_ranges(&text, &known);
        if let Some((at, _)) = trailing_mention(&text)
            && !marks.iter().any(|range| range.start == at)
        {
            marks.push(at..text.len());
        }
        let tint: Vec<(Range<usize>, gpui::Hsla, gpui::Hsla)> =
            marks.into_iter().map(|range| (range, brand::apricot(), brand::fox_orange().opacity(0.12))).collect();
        input.update(cx, |input, cx| input.set_highlights(tint, cx));
        // Who will answer, before you send (your notes call nobody this way): beside Send, or
        // under the box in a thread, where the row has no room for it.
        let shown = self.shown_key().unwrap_or_default();
        let answers = (!notes)
            .then(|| {
                let key = self.shown_key()?;
                let item = company.channels.iter().find(|item| item.name == key)?;
                let posts: &[Post] = self.ch.data.as_ref().filter(|data| data.name == key).map(|data| data.posts.as_slice()).unwrap_or(&[]);
                let thread = if in_thread { self.ch.thread.as_deref() } else { None };
                Some(who_answers(company, item, posts, thread, &text))
            })
            .flatten()
            .map(|answers| {
                let nobody = answers == Answers::Nobody;
                let faces: Vec<AnyElement> = match &answers {
                    Answers::Bots(ids) => ids
                        .iter()
                        .take(4)
                        .filter_map(|id| company.profile(id))
                        .map(|fox| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0))
                        .collect(),
                    _ => Vec::new(),
                };
                // Shrinks (and clips) before it pushes Send past the composer's edge.
                div().min_w_0().overflow_hidden().flex().child(probed(
                    format!("{place}-answers"),
                    crate::shell::molecules::composer::who_line(faces, answers_line_in(company, &shown, &answers), theme)
                        .when(nobody, |this| this.text_color(brand::apricot())),
                ))
            });
        let picker = trailing_mention(&text).map(|(_, word)| {
            let bots: Vec<(&str, &str)> =
                company.profiles.iter().filter(|fox| !fox.pending).map(|fox| (fox.id.as_str(), fox.name.as_str())).collect();
            let choices = picks(&bots, word, notes);
            let current = self.ch.pick.min(choices.len().saturating_sub(1));
            let channel_name = self.shown_key().unwrap_or_default();
            let mut rows: Vec<AnyElement> = Vec::new();
            for (ix, pick) in choices.iter().enumerate() {
                if !matches!(pick, Pick::Bot { .. }) && ix > 0 && matches!(choices[ix - 1], Pick::Bot { .. }) {
                    rows.push(div().my_1().h(px(1.0)).bg(theme.border).into_any_element());
                }
                let (mark, label, detail, status): (AnyElement, String, String, Option<AnyElement>) = match pick {
                    Pick::Bot { id, name } => {
                        let fox = company.profile(id);
                        let state = fox.map(|fox| crate::shell::templates::companies::worker_state(fox, &company.home));
                        (
                            crate::shell::molecules::foxes::fox_avatar(name, fox.and_then(|fox| fox.portrait.as_ref()), 24.0),
                            name.clone(),
                            fox.and_then(|fox| fox.role.clone()).unwrap_or_default(),
                            state.map(|state| {
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .child(crate::shell::templates::companies::status_label(state, format!("ch-pick-{id}"), theme, cx))
                                    .into_any_element()
                            }),
                        )
                    },
                    Pick::Channel => (
                        div().size(px(24.0)).flex().items_center().justify_center().rounded(px(6.0)).bg(theme.accent).text_xs().text_color(theme.muted_foreground).child("@").into_any_element(),
                        "@channel".into(),
                        t!("ch.everyone_in", name = channel_name).into_owned(),
                        None,
                    ),
                    Pick::Hire => (
                        div().size(px(24.0)).flex().items_center().justify_center().rounded(px(6.0)).bg(brand::fox_orange().opacity(0.1)).text_color(brand::apricot()).child("+").into_any_element(),
                        t!("ch.hire_someone").to_string(),
                        String::new(),
                        None,
                    ),
                };
                let hire = matches!(pick, Pick::Hire);
                let pick = pick.clone();
                rows.push(probed(
                    format!("{place}-pick-{ix}"),
                    div()
                        .id((if in_thread { "ch-thread-pick" } else { "ch-pick" }, ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .when(ix == current, |this| this.bg(theme.accent))
                        .hover(|this| this.bg(theme.accent))
                        .child(mark)
                        .child(div().flex_none().text_sm().when(!hire, |this| this.font_weight(FontWeight::SEMIBOLD)).child(label))
                        .child(div().flex_1().min_w_0().text_sm().text_color(theme.muted_foreground).truncate().child(detail))
                        .children(status)
                        .on_click(cx.listener(move |this, _, window, cx| this.apply_pick(in_thread, pick.clone(), window, cx))),
                ));
            }
            let what = match choices.get(current) {
                Some(Pick::Bot { name, .. }) if notes => t!("ch.pick_note", name = name).into_owned(),
                Some(Pick::Bot { name, .. }) => t!("ch.pick_starts", name = name).into_owned(),
                Some(Pick::Channel) => t!("ch.pick_channel").to_string(),
                Some(Pick::Hire) => t!("ch.pick_hire").to_string(),
                None => t!("ch.pick_none").to_string(),
            };
            div()
                .w(px(420.0))
                .max_w_full()
                .flex()
                .flex_col()
                .p_1()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .children(rows)
                .child(
                    div()
                        .mt_1()
                        .px_2()
                        .pt_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("ch.pick_keys", what = what).into_owned()),
                )
        });
        let slash = picker
            .is_none()
            .then(|| self.skills_picker(company, &input, &text, if in_thread { "nt-thread" } else { "nt" }, None, theme, cx))
            .flatten();
        let id: &'static str = if in_thread { "ch-thread-send" } else { "ch-send" };
        // The + menu: Photos & Files (⌘U), Screenshot, Mention a bot. Files go into the channel's
        // folder and the post names them.
        let weak = cx.entity().downgrade();
        let act = |act: crate::shell::molecules::composer::PageAct| -> crate::shell::molecules::composer::Handler {
            let (weak, act) = (weak.clone(), std::rc::Rc::new(act));
            std::rc::Rc::new(move |window, cx| {
                let act = act.clone();
                let _ = weak.update(cx, |this, cx| act(this, window, cx));
            })
        };
        let mention_input = input.clone();
        let draft_input = input.clone();
        let attach = crate::shell::molecules::composer::attach_menu(
            place,
            self.ch.attach_menu == Some(in_thread),
            theme,
            cx.listener(move |this, open: &bool, _, cx| {
                this.ch.attach_menu = open.then_some(in_thread);
                cx.notify();
            }),
            act(Box::new(move |this, _, cx| {
                this.ch.attach_menu = None;
                this.channel_attach(in_thread, cx);
            })),
            act(Box::new(move |this, _, cx| {
                this.ch.attach_menu = None;
                let job = cx.background_executor().spawn(async { attachments::capture_screen() });
                cx.spawn(async move |this, cx| {
                    let found = job.await;
                    let _ = this.update(cx, |this, cx| match found {
                        Ok(Some(path)) => this.add_attachments(in_thread, vec![path], cx),
                        Ok(None) => {},
                        Err(error) => {
                            this.co.error = Some(error);
                            cx.notify();
                        },
                    });
                })
                .detach();
            })),
            Some(act(Box::new(move |this, window, cx| {
                this.ch.attach_menu = None;
                let text = mention_input.read(cx).text().to_string();
                let gap = if text.is_empty() || text.ends_with(char::is_whitespace) { "" } else { " " };
                mention_input.update(cx, |input, cx| input.set_text(format!("{text}{gap}@"), window, cx));
                let handle = mention_input.focus_handle(cx);
                window.focus(&handle, cx);
                cx.notify();
            }))),
            // New task: drafted at the right from what the box holds (Create task empties it).
            Some(act(Box::new(move |this, window, cx| {
                this.ch.attach_menu = None;
                this.draft_from_box(draft_input.clone(), None, window, cx);
            }))),
        );
        // The mic starts the system's dictation into this box: speak, and the words (Korean
        // too) land in the box; ↵ sends as usual. Click again, Esc or Fn ends it.
        let mic = probed(
            format!("{place}-mic"),
            div()
                .id(if in_thread { "ch-thread-mic" } else { "ch-mic" })
                .flex_none()
                .p_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(theme.muted_foreground)
                .hover(|this| this.text_color(theme.foreground).bg(theme.accent))
                .child(icon(crate::tokens::icons::MIC).size(px(14.0)).text_color(theme.muted_foreground))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let input = if in_thread { this.ch.reply.clone() } else { this.ch.composer.clone() };
                    let handle = input.focus_handle(cx);
                    window.focus(&handle, cx);
                    // After the focus lands, so the words go to this box.
                    window.defer(cx, |_, _| crate::platform::start_dictation());
                })),
        );
        let attached = if in_thread { &self.ch.reply_files } else { &self.ch.files };
        // A held picture's chip opens its preview.
        let chips = crate::shell::molecules::composer::chips(
            place,
            attached,
            theme,
            |ix| {
                is_image(&attached[ix]).then(|| act(Box::new(move |this, window, cx| this.open_preview(in_thread, ix, window, cx))))
            },
            |ix| act(Box::new(move |this, _, cx| this.remove_attachment(in_thread, ix, cx))),
        );
        let can_send = !text.trim().is_empty() || !attached.is_empty();
        // The @ and / lists float over the posts, just above the box, as on the board.
        let float = (picker.is_some() || slash.is_some()).then(|| {
            div()
                .absolute()
                .left_0()
                .bottom_full()
                .pb_2()
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .shadow_lg()
                .children(picker)
                .children(slash)
        });
        let blur_input = input.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| this.composer_key(in_thread, event, window, cx)))
            // Files dropped on the box attach as + does.
            .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| this.add_attachments(in_thread, paths.paths().to_vec(), cx)))
            // A click anywhere else leaves the box, as in a chat app.
            .on_mouse_down_out(move |_, window, cx| {
                if blur_input.read(cx).is_focused(window) {
                    window.blur(cx);
                }
            })
            .children(float)
            .child(
                crate::shell::molecules::composer::frame(theme)
                    .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.border_color(brand::fox_orange()))
                    .children(chips)
                    .child(crate::shell::molecules::composer::text_area(format!("{place}-text"), input))
                    .child(
                        crate::shell::molecules::composer::footer()
                            .child(attach)
                            .children(answers)
                            .child(div().flex_1())
                            .child(mic)
                            .child(crate::shell::molecules::composer::send_circle(
                                id,
                                can_send,
                                cx.listener(move |this, _, window, cx| this.send_channel_post(in_thread, window, cx)),
                            )),
                    ),
            )
            .into_any_element()
    }
}

/// Who answers what is typed in a channel's composer, as `channel::post` will call them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Answers {
    /// These bots, by id: the ones it @-mentions, else the channel's (or, with no bot members,
    /// the company's) bots, the lead or the thread's bots.
    Bots(Vec<String>),
    /// `@channel` and no bot: the members get it as a message.
    Members,
    /// Nobody: no bot can answer (none hired and unpaused, no lead), or a thread with no bot.
    Nobody,
}

/// Who answers `text` sent in `channel` (in the thread under `thread`, if any).
pub(in crate::shell) fn who_answers(company: &CompanyView, channel: &channel::Channel, posts: &[Post], thread: Option<&str>, text: &str) -> Answers {
    let bots: Vec<(&str, &str)> = company.profiles.iter().map(|fox| (fox.id.as_str(), fox.name.as_str())).collect();
    let named = channel::mentions_among(&bots, text);
    let workers: Vec<String> = named
        .iter()
        .filter_map(|mention| match mention {
            channel::Mention::Worker(id) => Some(id.clone()),
            _ => None,
        })
        .collect();
    if !workers.is_empty() {
        return Answers::Bots(workers);
    }
    if named.contains(&channel::Mention::Channel) {
        return Answers::Members;
    }
    if !named.is_empty() {
        return Answers::Nobody;
    }
    let hired = |id: &str| company.profile(id).is_some_and(|fox| !fox.pending);
    // A thread whose bots can't be told goes as a post naming nobody outside one does.
    let in_thread = thread.map(|root| channel::thread_bots(posts, root, hired)).filter(|bots| !bots.is_empty());
    let called = match in_thread {
        Some(bots) => bots,
        None if channel.unmentioned == Unmentioned::Lead => company.lead(channel.project.as_deref()).map(|fox| vec![fox.id.clone()]).unwrap_or_default(),
        None if channel.unmentioned == Unmentioned::Everyone => {
            let bots: Vec<channel::ChannelBot> = company
                .profiles
                .iter()
                .map(|fox| channel::ChannelBot { id: &fox.id, pending: fox.pending, paused: fox.paused_reason.is_some() })
                .collect();
            channel::pick_everyone(&channel.members, &bots)
        },
        None => Vec::new(),
    };
    if called.is_empty() { Answers::Nobody } else { Answers::Bots(called) }
}

/// Whether Loomfox's note that bots couldn't be woken (`note`) offers Try again: it names some
/// whose agent didn't start, and since it (`later`, the thread's posts after it) there is no
/// newer such note for the same post, not every one of them has answered, and none is reading
/// the post now (`reading`, the bots woken for it).
fn offers_try_again(note: &Post, later: &[&Post], reading: &[&str]) -> bool {
    let Some(ask) = note.not_woken.as_ref().filter(|ask| note.by == channel::LOOMFOX && !ask.bots.is_empty()) else { return false };
    let newer = later.iter().any(|post| post.by == channel::LOOMFOX && post.not_woken.as_ref().is_some_and(|other| other.post == ask.post));
    let answered = ask.bots.iter().all(|bot| later.iter().any(|post| post.by == *bot));
    let woken = ask.bots.iter().any(|bot| reading.contains(&bot.as_str()));
    !newer && !answered && !woken
}

/// A thread's replies split for the main column: those shown under its post (each bot's first
/// answer, an answer made into a task (`made`), and Loomfox's ask for your OK while a bot waits
/// on it) and the rest, in thread order.
fn inline_answers<'a>(
    company: &CompanyView,
    channel: &str,
    thread: &[&'a Post],
    made: &std::collections::HashMap<String, Vec<String>>,
) -> (Vec<&'a Post>, Vec<&'a Post>) {
    let mut answered: BTreeSet<&str> = BTreeSet::new();
    let (mut inline, mut rest) = (Vec::new(), Vec::new());
    for post in thread {
        let first = company.profile(&post.by).is_some() && answered.insert(post.by.as_str());
        let held = post.by == channel::LOOMFOX
            && post.needs_ok.as_ref().is_some_and(|ask| !ask.bots.iter().all(|bot| company.allows_in(bot, channel)));
        // Why bots it called couldn't be woken stays in sight, with Try again.
        let held = held || (post.by == channel::LOOMFOX && post.not_woken.is_some());
        // An answer made into a task stays in sight, with the task's card.
        let tasked = company.profile(&post.by).is_some() && made.contains_key(&post.id);
        if first || held || tasked { inline.push(*post) } else { rest.push(*post) }
    }
    (inline, rest)
}

/// The composer's line for [`Answers`]: "Morgan answers", "Wren and Fern answer".
pub(in crate::shell) fn answers_line(company: &CompanyView, answers: &Answers) -> String {
    match answers {
        Answers::Bots(ids) => {
            let names: Vec<String> = ids.iter().map(|id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone())).collect();
            let who = match names.as_slice() {
                [one] => return t!("ch.answers_one", name = one).into_owned(),
                [rest @ .., last] => t!("common.and_list", rest = rest.join(", "), last = last).into_owned(),
                [] => String::new(),
            };
            t!("ch.answers_many", names = who).into_owned()
        },
        Answers::Members => t!("ch.answers_members").to_string(),
        // Never "Nobody answers" while a bot is hired: an @-mention still reaches it.
        Answers::Nobody if any_hired(company) => t!("ch.answers_mention").to_string(),
        Answers::Nobody => t!("ch.answers_nobody").to_string(),
    }
}

/// Whether the company has a hired bot (not waiting on its hire approval).
fn any_hired(company: &CompanyView) -> bool {
    company.profiles.iter().any(|fox| !fox.pending)
}

/// An empty channel's line: who answers a post that names nobody, as the composer says it
/// ("Post here and Reed, Riley and Sage answer, or @-mention one bot").
pub(in crate::shell) fn empty_line(company: &CompanyView, channel: &channel::Channel) -> String {
    match who_answers(company, channel, &[], None, "") {
        Answers::Bots(ids) => t!("ch.empty", line = answers_line(company, &Answers::Bots(ids))).into_owned(),
        _ if any_hired(company) => t!("ch.empty_mention").into_owned(),
        _ => t!("ch.empty_no_bots").into_owned(),
    }
}

/// [`answers_line`], with who of them waits for folder access in `channel` (asked in Needs you,
/// not allowed yet): "Mira, Nadia and Theo answer · Reed is waiting for folder access".
pub(in crate::shell) fn answers_line_in(company: &CompanyView, channel: &str, answers: &Answers) -> String {
    let line = answers_line(company, answers);
    let Answers::Bots(ids) = answers else { return line };
    let waiting: Vec<String> = ids
        .iter()
        .filter(|id| {
            company.profile(id).is_some_and(|fox| !fox.trust_folders)
                && company.home.approvals.iter().any(|item| {
                    item.kind == loomfox_core::approval::Kind::Access
                        && item.status != loomfox_core::approval::Status::Approved
                        && item.channel.as_deref() == Some(channel)
                        && item.access.as_ref().is_some_and(|ask| ask.waiters().iter().any(|waiter| waiter.fox == **id))
                })
        })
        .map(|id| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.clone()))
        .collect();
    match waiting.as_slice() {
        [] => line,
        // Everyone who answers waits: the names are in the line already.
        all if all.len() > 1 && all.len() == ids.len() => t!("ch.wait_all", line = line).into_owned(),
        [one] => t!("ch.wait_one", line = line, name = one).into_owned(),
        [rest @ .., last] => t!("ch.wait_many", line = line, names = t!("common.and_list", rest = rest.join(", "), last = last)).into_owned(),
    }
}

/// What sending `text` does with a `/name` command at its start: `None` when it names no
/// skill (an ordinary message), else the skill's name if it is one of your `skills`, or why it
/// is refused.
pub(in crate::shell) fn slash_command<'a>(text: &'a str, skills: &[(String, String)]) -> Option<Result<&'a str, String>> {
    let (name, _) = loomfox_core::notes_skill::parse(text)?;
    Some(if skills.iter().any(|(skill, _)| skill == name) { Ok(name) } else { Err(t!("ch.no_skill", name = name).into_owned()) })
}

/// What `/name …` sent in a bot's chat is ([`dm_slash`]).
#[derive(Debug, PartialEq, Eq)]
pub(in crate::shell) enum Slash<'a> {
    /// One of your skills, which runs in your notes.
    Skill(&'a str),
    /// A command of the bot's agent, typed into the bot's session.
    Agent(&'a str),
    /// Neither: why.
    Refused(String),
}

/// What sending `text` in a bot's chat does with a `/name` at its start: `None` for an ordinary
/// message; else one of your `skills` (they come first, whatever the agent has), else a command
/// of the bot's `agent` (its name and caps), else refused, saying what can be typed.
pub(in crate::shell) fn dm_slash<'a>(text: &'a str, skills: &[(String, String)], agent: Option<(&str, &loomfox_core::agents::Caps)>) -> Option<Slash<'a>> {
    let (name, _) = loomfox_core::notes_skill::parse(text)?;
    if skills.iter().any(|(skill, _)| skill == name) {
        return Some(Slash::Skill(name));
    }
    Some(match agent {
        Some((_, caps)) if loomfox_core::agents::command(caps, name).is_some() => Slash::Agent(name),
        Some((agent, caps)) if !caps.commands.is_empty() => Slash::Refused(t!("dm.no_command", name = name, agent = agent).into_owned()),
        _ => Slash::Refused(t!("ch.no_skill", name = name).into_owned()),
    })
}

/// What New channel will name the channel, as typed so far.
pub(in crate::shell) fn clean_preview(text: &str) -> String {
    channel::clean_name(text)
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// "→ <lead> will hand this out" under a post that named nobody. On a post that just came it
/// types in and its arrow nudges 2px once; under Reduce Motion it only fades in.
/// "Fern", "Fern and Wren", "Fern, Wren and Pip".
pub(in crate::shell) fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => t!("common.and_list", rest = rest.join(", "), last = last).into_owned(),
    }
}

fn relay_line(select: &TextSelection, id: &str, words: String, arrived: bool, theme: &Theme, cx: &App) -> AnyElement {
    // Selectable once typed in (`id` keys it among the list's pieces).
    let line = |arrow_nudge: f32, words: String| {
        div()
            .flex()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().ml(px(arrow_nudge)).mr(px(4.0 - arrow_nudge)).child("→"))
            .child(div().min_w_0().child(selectable_text::text(select, id.to_string(), StyledText::new(SharedString::from(words)))))
    };
    if !arrived {
        return line(0.0, words).into_any_element();
    }
    if motion::reduced(cx) {
        return line(0.0, words)
            .with_animation(SharedString::from(format!("relay-{id}")), Animation::new(changes::paced(motion::REDUCED)), |this, t| this.opacity(t))
            .into_any_element();
    }
    let chars: Vec<char> = words.chars().collect();
    let theme = theme.clone();
    div()
        .with_animation(
            SharedString::from(format!("relay-{id}")),
            Animation::new(changes::paced(motion::ENTER * 2)),
            move |this, t| {
                // Typed in over the first part; the arrow nudges once as the line completes.
                let typed = (motion::ease_out((t / 0.7).min(1.0)) * chars.len() as f32).ceil() as usize;
                let nudge = if t > 0.7 { 2.0 * (std::f32::consts::PI * (t - 0.7) / 0.3).sin() } else { 0.0 };
                let words: String = chars.iter().take(typed).collect();
                this.child(
                    div()
                        .flex()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().ml(px(nudge)).mr(px(4.0 - nudge)).child("→"))
                        .child(words),
                )
            },
        )
        .into_any_element()
}


/// The line that ends a copied answer: "Wren · claude · claude-opus-5-5 · session 1 · Run 10 ·
/// 623k tokens · $0.68 · done". What wasn't recorded is left out.
fn answer_status(
    name: &str,
    run: &crate::data::DispatchView,
    trace: &loomfox_core::run_trace::Trace,
    session: Option<usize>,
    ended: Option<&crate::data::ChannelRun>,
    state: loomfox_core::run_trace::State,
) -> String {
    use loomfox_core::run_trace::State;
    let state = match state {
        State::Running => "working",
        State::Done => "done",
        State::Failed => "failed",
        State::Stopped => "interrupted",
    };
    crate::shell::organisms::ai::model::copy_status(&[
        Some(name.to_string()),
        run.session.as_ref().map(|session| session.agent.clone()),
        trace.context.as_ref().map(|context| context.model.clone()),
        session.map(|n| format!("session {n}")),
        Some(ended.map(crate::shell::organisms::chat_cards::run_total_line).unwrap_or_else(|| format!("Run {}", run.n))),
        Some(state.to_string()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::molecules::attachments::attachable_name;

    /// A company of Morgan (CEO), Piper and Wren under Morgan, and a project led by Piper.
    #[test]
    fn each_bots_first_answer_and_a_held_ask_sit_under_the_post() {
        let company = studio();
        let post = |id: &str, by: &str| Post { id: id.into(), by: by.into(), thread: Some("p0".into()), ..Post::default() };
        let held = Post { needs_ok: Some(channel::NeedsOk { post: "p0".into(), bots: vec!["wren".into()] }), ..post("p3", channel::LOOMFOX) };
        let (a, b, you, c, d) = (post("p1", "morgan"), post("p2", "piper"), post("p4", GOD), post("p5", "morgan"), post("p6", "piper"));
        let thread = vec![&a, &b, &held, &you, &c, &d];
        let (inline, rest) = inline_answers(&company, "contribution", &thread, &std::collections::HashMap::new());
        let ids = |posts: Vec<&Post>| posts.iter().map(|post| post.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(inline), ["p1", "p2", "p3"]);
        assert_eq!(ids(rest), ["p4", "p5", "p6"], "follow-ups wait behind \"3 more in thread\"");
        // Morgan's second answer made into a task stays in sight with its card.
        let made = std::collections::HashMap::from([("p5".to_string(), vec!["OPN-7".to_string()])]);
        let (inline, rest) = inline_answers(&company, "contribution", &thread, &made);
        assert_eq!(ids(inline), ["p1", "p2", "p3", "p5"]);
        assert_eq!(ids(rest), ["p4", "p6"]);
        // Why bots couldn't be woken for the post stays under it too, even after others answered.
        let failed = Post { not_woken: Some(channel::NeedsOk { post: "p0".into(), bots: vec!["piper".into()] }), ..post("p7", channel::LOOMFOX) };
        let thread = vec![&a, &you, &c, &failed];
        let (inline, rest) = inline_answers(&company, "contribution", &thread, &std::collections::HashMap::new());
        assert_eq!(ids(inline), ["p1", "p7"]);
        assert_eq!(ids(rest), ["p4", "p5"]);
    }

    /// Try again on a note for bots that didn't start: still there once another bot answered;
    /// gone once each of them answered, on the older note once a newer one says it again, and
    /// while one of them is reading the post.
    #[test]
    fn try_again_stays_until_the_bot_it_names_answers() {
        let at = |id: &str, by: &str| Post { id: id.into(), by: by.into(), thread: Some("p0".into()), ..Post::default() };
        let failed = |id: &str| Post { not_woken: Some(channel::NeedsOk { post: "p0".into(), bots: vec!["mira".into()] }), ..at(id, channel::LOOMFOX) };
        let note = failed("n1");
        assert!(offers_try_again(&note, &[], &[]));
        let nadia = at("p2", "nadia");
        assert!(offers_try_again(&note, &[&nadia], &[]), "another bot answered");
        let mira = at("p3", "mira");
        assert!(!offers_try_again(&note, &[&nadia, &mira], &[]), "Mira answered");
        let again = failed("n2");
        assert!(!offers_try_again(&note, &[&again], &[]) && offers_try_again(&again, &[], &[]), "only on the newest");
        assert!(!offers_try_again(&note, &[], &["mira"]), "Mira is reading it");
        let paused = Post { not_woken: Some(channel::NeedsOk { post: "p0".into(), bots: Vec::new() }), ..at("n3", channel::LOOMFOX) };
        assert!(!offers_try_again(&paused, &[], &[]), "nobody to try again");
        let by_a_bot = Post { not_woken: note.not_woken.clone(), ..at("n4", "mira") };
        assert!(!offers_try_again(&by_a_bot, &[], &[]), "only a note of Loomfox's offers it");
    }

    fn studio() -> CompanyView {
        let bot = |id: &str, name: &str, role: Option<&str>, reports_to: &str| crate::data::FoxView {
            id: id.into(),
            name: name.into(),
            role: role.map(str::to_string),
            reports_to: reports_to.into(),
            ..Default::default()
        };
        CompanyView {
            profiles: vec![
                bot("morgan", "Morgan", Some("CEO"), loomfox_core::fox::GOD),
                bot("piper", "Piper", Some("Publishing"), "morgan"),
                bot("wren", "Wren", None, "morgan"),
            ],
            projects: vec![crate::data::ProjectView {
                id: "weekly-video".into(),
                name: "weekly-video".into(),
                path: std::path::PathBuf::from("/p/weekly-video"),
                repo: None,
                external: None,
                hidden: false,
                icon: None,
                detached: None,
                hooks_off: false,
                editor: None,
                land_on_main: None,
                lead: Some("piper".into()),
            }],
            ..CompanyView::default()
        }
    }

    fn said(id: &str, by: &str, thread: Option<&str>) -> Post {
        Post { id: id.into(), by: by.into(), thread: thread.map(str::to_string), ..Post::default() }
    }

    /// The composer says who answers: who the text names, else the lead (the project's, else
    /// the CEO), else the bots in the thread; nobody, when no one will.
    #[test]
    fn the_composer_says_who_answers() {
        let company = studio();
        let general = Channel { name: "general".into(), unmentioned: Unmentioned::Lead, ..Channel::default() };
        let video = Channel { name: "episode-15".into(), project: Some("weekly-video".into()), unmentioned: Unmentioned::Lead, ..Channel::default() };
        // The default: every bot in the channel that is hired.
        let all = Channel { name: "all".into(), members: vec!["wren".into(), "piper".into(), "gone".into()], ..Channel::default() };
        assert_eq!(who_answers(&company, &all, &[], None, "ship it"), Answers::Bots(vec!["wren".into(), "piper".into()]));
        // No bot members: every hired, unpaused bot in the company, as `channel::post` sends it.
        let empty = Channel { name: "contribution".into(), goal: Some(1), ..Channel::default() };
        assert_eq!(who_answers(&company, &empty, &[], None, "hi"), Answers::Bots(vec!["morgan".into(), "piper".into(), "wren".into()]));
        assert_eq!(answers_line(&company, &who_answers(&company, &empty, &[], None, "hi")), "Morgan, Piper and Wren answer");
        let mut held = studio();
        held.profiles[1].pending = true;
        held.profiles[2].paused_reason = Some("budget".into());
        assert_eq!(who_answers(&held, &empty, &[], None, "hi"), Answers::Bots(vec!["morgan".into()]), "not a pending or paused bot");
        assert_eq!(who_answers(&held, &all, &[], None, "hi"), Answers::Nobody, "members only, and none can answer");
        held.profiles[0].paused_reason = Some("budget".into());
        assert_eq!(who_answers(&held, &empty, &[], None, "hi"), Answers::Nobody, "no bot can answer");
        // Each case agrees with core's rule.
        for (view, room) in [(&company, &empty), (&company, &all), (&held, &empty), (&held, &all)] {
            let bots: Vec<channel::ChannelBot> = view
                .profiles
                .iter()
                .map(|fox| channel::ChannelBot { id: &fox.id, pending: fox.pending, paused: fox.paused_reason.is_some() })
                .collect();
            let core = channel::pick_everyone(&room.members, &bots);
            let expected = if core.is_empty() { Answers::Nobody } else { Answers::Bots(core) };
            assert_eq!(who_answers(view, room, &[], None, "hi"), expected);
        }
        let bots = |ids: &[&str]| Answers::Bots(ids.iter().map(|id| id.to_string()).collect());
        assert_eq!(who_answers(&company, &general, &[], None, "ship it"), bots(&["morgan"]), "the CEO, with no project");
        assert_eq!(who_answers(&company, &video, &[], None, "ship it"), bots(&["piper"]), "the project's lead");
        assert_eq!(who_answers(&company, &general, &[], None, "@Wren and @piper look"), bots(&["wren", "piper"]));
        assert_eq!(who_answers(&company, &general, &[], None, "@channel heads up"), Answers::Members);
        // In a thread: the bots who posted there, whatever the channel's setting.
        let posts = [said("p1", loomfox_core::fox::GOD, None), said("p2", "wren", Some("p1")), said("p3", loomfox_core::fox::GOD, Some("p1"))];
        assert_eq!(who_answers(&company, &general, &posts, Some("p1"), "thanks"), bots(&["wren"]));
        // A thread no bot is in (or whose bots' posts are unverified): as a post naming nobody.
        assert_eq!(who_answers(&company, &general, &posts[..1], Some("p1"), "thanks"), bots(&["morgan"]), "a thread no bot is in");
        assert_eq!(who_answers(&CompanyView::default(), &general, &[], None, "hello"), Answers::Nobody, "no bots yet");
    }


    #[test]
    fn the_answers_line_names_them() {
        let company = studio();
        assert_eq!(answers_line(&company, &Answers::Bots(vec!["morgan".into()])), "Morgan answers");
        assert_eq!(answers_line(&company, &Answers::Bots(vec!["wren".into(), "piper".into()])), "Wren and Piper answer");
        assert_eq!(answers_line(&company, &Answers::Bots(vec!["morgan".into(), "wren".into(), "piper".into()])), "Morgan, Wren and Piper answer");
        assert_eq!(answers_line(&company, &Answers::Nobody), "@-mention a bot to have it answer", "never \"Nobody\" while a bot is hired");
        assert_eq!(answers_line(&CompanyView::default(), &Answers::Nobody), "Nobody answers yet: hire a bot");
    }

    /// An empty channel says who answers a post there, by the same rule as the composer: every
    /// hired, unpaused bot when it lists none, else its bot members.
    #[test]
    fn an_empty_channel_says_who_answers_a_post() {
        let company = studio();
        let empty = Channel { name: "contribution".into(), ..Channel::default() };
        assert_eq!(empty_line(&company, &empty), "No messages yet. Post here and Morgan, Piper and Wren answer, or @-mention one bot.");
        let one = Channel { name: "design".into(), members: vec!["wren".into()], ..Channel::default() };
        assert_eq!(empty_line(&company, &one), "No messages yet. Post here and Wren answers, or @-mention one bot.");
        let lead = Channel { name: "general".into(), unmentioned: Unmentioned::Lead, ..Channel::default() };
        assert_eq!(empty_line(&company, &lead), "No messages yet. Post here and Morgan answers, or @-mention one bot.");
        // Its members are paused: a mention still reaches another bot, so no "Nobody".
        let mut held = studio();
        held.profiles[2].paused_reason = Some("budget".into());
        let paused = Channel { name: "design".into(), members: vec!["wren".into()], ..Channel::default() };
        assert_eq!(empty_line(&held, &paused), "No messages yet. @-mention a bot and it answers here.");
        assert_eq!(empty_line(&CompanyView::default(), &empty), "No messages yet. Hire a bot and it answers here.");
    }

    #[test]
    fn a_slash_command_runs_a_skill_of_yours_and_refuses_any_other() {
        let skills = vec![("summarize".to_string(), "Sum it up".to_string())];
        assert_eq!(slash_command("/summarize the launch", &skills), Some(Ok("summarize")));
        assert_eq!(slash_command("  /summarize", &skills), Some(Ok("summarize")));
        assert_eq!(slash_command("/nope do it", &skills), Some(Err("No skill named /nope".to_string())));
        assert_eq!(slash_command("hi /summarize", &skills), None, "only a / at the start is a command");
        assert_eq!(slash_command("plain words", &skills), None);
        assert_eq!(slash_command("/ alone", &skills), None);
    }

    /// In a bot's chat `/name` is your skill first, else its agent's own command, else refused
    /// with what can be typed. Each agent has its own commands.
    #[test]
    fn a_slash_command_in_a_dm_is_your_skill_then_the_agents_command() {
        use loomfox_core::agents::{CLAUDE, CODEX, GEMINI};
        let skills = vec![("mcp".to_string(), "Mine".to_string()), ("summarize".to_string(), String::new())];
        let claude = Some(("Claude Code", &CLAUDE));
        assert_eq!(dm_slash("/mcp", &skills, claude), Some(Slash::Skill("mcp")), "yours win a clash");
        assert_eq!(dm_slash("/mcp", &[], claude), Some(Slash::Agent("mcp")));
        assert_eq!(dm_slash("/login", &skills, claude), Some(Slash::Agent("login")));
        assert_eq!(dm_slash("  /model opus", &skills, claude), Some(Slash::Agent("model")));
        assert_eq!(dm_slash("/plugin install sume", &[], claude), Some(Slash::Agent("plugin")));
        assert_eq!(dm_slash("/agents", &[], claude), Some(Slash::Agent("agents")));
        assert_eq!(dm_slash("/skills", &[], claude), Some(Slash::Agent("skills")));
        let mine = vec![("skills".to_string(), "Mine".to_string())];
        assert_eq!(dm_slash("/skills", &mine, claude), Some(Slash::Skill("skills")), "a skill named like a command wins");
        let refused = "/exit isn't one of your skills or a Claude Code command. Type / to see what you can use.";
        assert_eq!(dm_slash("/exit", &skills, claude), Some(Slash::Refused(refused.into())), "one that ends the session isn't offered");
        let codex = Some(("Codex", &CODEX));
        assert_eq!(dm_slash("/mcp login sume", &[], codex), Some(Slash::Agent("mcp")));
        assert_eq!(dm_slash("/plugins", &[], codex), Some(Slash::Agent("plugins")));
        assert_eq!(dm_slash("/skills", &[], codex), Some(Slash::Agent("skills")));
        assert_eq!(dm_slash("/login", &[], codex), Some(Slash::Refused("/login isn't one of your skills or a Codex command. Type / to see what you can use.".into())));
        assert_eq!(dm_slash("/mcp", &[], Some(("Gemini CLI", &GEMINI))), Some(Slash::Refused("No skill named /mcp".into())), "no commands known");
        assert_eq!(dm_slash("/mcp", &[], None), Some(Slash::Refused("No skill named /mcp".into())));
        assert_eq!(dm_slash("use /mcp", &skills, claude), None, "only a / at the start");
        assert_eq!(dm_slash("/Users/me/notes", &skills, claude), None, "a path is a message");
    }

    #[test]
    fn the_picker_follows_the_word_being_typed() {
        assert_eq!(trailing_mention("hey @fe"), Some((4, "fe")));
        assert_eq!(trailing_mention("@"), Some((0, "")));
        assert_eq!(trailing_mention("mail me@home"), None, "an address isn't a mention");
        assert_eq!(trailing_mention("@fern done"), None, "the word was finished");
        assert_eq!(trailing_mention("no at"), None);
    }

    #[test]
    fn the_picker_offers_bots_then_the_channel_then_a_hire() {
        let bots = [("fern", "Fern"), ("wren", "Wren"), ("morgan", "Morgan")];
        let bot = |id: &str, name: &str| Pick::Bot { id: id.into(), name: name.into() };
        assert_eq!(picks(&bots, "", false), [bot("fern", "Fern"), bot("wren", "Wren"), bot("morgan", "Morgan"), Pick::Channel, Pick::Hire]);
        assert_eq!(picks(&bots, "Wr", false), [bot("wren", "Wren"), Pick::Hire], "no match for @channel; Hire is always last");
        assert_eq!(picks(&bots, "ch", false), [Pick::Channel, Pick::Hire]);
        assert_eq!(picks(&bots, "", true), [bot("fern", "Fern"), bot("wren", "Wren"), bot("morgan", "Morgan")], "notes call nobody else");
        let many: Vec<(String, String)> = (0..9).map(|n| (format!("b{n}"), format!("B{n}"))).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
        assert_eq!(picks(&many, "b", true).len(), 6);
    }

    /// A task made from an answer is that answer's: by the note's link, or, for a note from
    /// before notes kept one, the newest bot answer above it in its thread.
    #[test]
    fn a_made_note_gives_its_task_to_the_answer_it_came_from() {
        let post = |id: &str, by: &str, text: &str| Post { id: id.into(), by: by.into(), text: text.into(), thread: Some("p0".into()), ..Post::default() };
        let linked = Post { made_from: Some("p1".into()), ..post("n1", channel::LOOMFOX, "Made OPN-7 from this answer") };
        let posts = [
            post("p1", "theo", "Write the checklist."),
            post("p2", "nadia", "And the changelog."),
            linked,
            post("p3", GOD, "Thanks"),
            post("n2", channel::LOOMFOX, &t!("ch.made_from_answer", id = "OPN-8")),
            // Another note naming a task is no "made from" note.
            post("n3", channel::LOOMFOX, "OPN-9 is done: Ship it"),
        ];
        let made = made_from_answers(&posts);
        assert_eq!(made.get("p1"), Some(&vec!["OPN-7".to_string()]));
        assert_eq!(made.get("p2"), Some(&vec!["OPN-8".to_string()]), "the newest bot answer above the old note");
        assert_eq!(made.len(), 2);
        // The answer owns the card, never the note.
        let owners = card_owners(posts.iter(), &made);
        assert_eq!(owners.get("OPN-7").map(String::as_str), Some("p1"));
        assert_eq!(owners.get("OPN-8").map(String::as_str), Some("p2"));
        assert_eq!(owners.get("OPN-9"), None, "Loomfox's notes draw no card, so they own none");
    }

    /// A Loomfox note naming a task first leaves the card to the bot post naming it after.
    #[test]
    fn a_note_naming_a_task_first_leaves_its_card_to_the_next_post() {
        let post = |id: &str, by: &str, text: &str| Post { id: id.into(), by: by.into(), text: text.into(), ..Post::default() };
        let posts = [post("n1", channel::LOOMFOX, "OPN-6 is in review: Research forge"), post("p1", "mira", "OPN-6 is ready for you.")];
        assert_eq!(card_owners(posts.iter(), &std::collections::HashMap::new()).get("OPN-6").map(String::as_str), Some("p1"));
    }

    #[test]
    fn a_task_card_shows_once_under_the_first_post_naming_it() {
        let post = |id: &str, text: &str| Post { id: id.into(), text: text.into(), ..Post::default() };
        let posts = [
            post("p1", "On it. I made ALX-11."),
            post("p2", "ALX-12 created, depends on ALX-11."),
            post("p3", "ALX-11 and ALX-12 both in review."),
        ];
        let none = std::collections::HashMap::new();
        let owners = card_owners(posts.iter(), &none);
        assert_eq!(owners.get("ALX-11").map(String::as_str), Some("p1"));
        assert_eq!(owners.get("ALX-12").map(String::as_str), Some("p2"));
        assert_eq!(owners.len(), 2, "p3 names nothing new, so it shows no card");
        // A view without the first post (a thread) gives the card to its own first naming.
        assert_eq!(card_owners(posts[1..].iter(), &none).get("ALX-11").map(String::as_str), Some("p2"));
    }

    #[test]
    fn attached_pictures_show_as_pictures_with_their_size() {
        use std::path::Path;
        assert!(is_image(Path::new("Mug.JPG")) && is_image(Path::new("a.webp")));
        // HEIC can't be drawn here, so it stays a file.
        assert!(!is_image(Path::new("bowl-set.heic")) && !is_image(Path::new("notes.md")));
        assert_eq!((size_words(512), size_words(60_638), size_words(2_400_000)), ("512 bytes".into(), "60 KB".into(), "2.4 MB".into()));
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("vase.png");
        image::RgbImage::new(30, 40).save(&png).unwrap();
        let bytes = std::fs::metadata(&png).unwrap().len();
        assert_eq!(image_facts(&png), format!("{} · 30 × 40", size_words(bytes)));
        assert_eq!(image_facts(&dir.path().join("gone.png")), "");
    }

    #[test]
    fn an_attached_file_gets_a_name_a_post_can_name() {
        assert_eq!(attachable_name("My Report (1).pdf"), "My-Report-1.pdf");
        assert_eq!(attachable_name("견적서 최종.xlsx"), "견적서-최종.xlsx");
        assert_eq!(attachable_name("a.png"), "file-a.png");
        for name in ["My Report (1).pdf", "견적서 최종.xlsx", "logo.png", "a.png"] {
            let named = attachable_name(name);
            assert_eq!(file_words(&named), [named.as_str()], "{name}");
        }
    }

    #[test]
    fn attaching_copies_into_the_folder_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        std::fs::create_dir_all(&from).unwrap();
        let file = from.join("plan v2.md");
        std::fs::write(&file, "one").unwrap();
        let channel = dir.path().join("channel");
        assert_eq!(attach_into(&channel, std::slice::from_ref(&file)).unwrap(), ["plan-v2.md"]);
        std::fs::write(&file, "two").unwrap();
        assert_eq!(attach_into(&channel, &[file]).unwrap(), ["plan-v2-2.md"]);
        assert_eq!(std::fs::read_to_string(channel.join("plan-v2.md")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(channel.join("plan-v2-2.md")).unwrap(), "two");
    }

    #[cfg(unix)]
    #[test]
    fn attaching_never_writes_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plan.md");
        std::fs::write(&file, "mine").unwrap();
        let channel = dir.path().join("channel");
        std::fs::create_dir_all(&channel).unwrap();
        let outside = dir.path().join("outside.md");
        std::os::unix::fs::symlink(&outside, channel.join("plan.md")).unwrap();
        assert_eq!(attach_into(&channel, std::slice::from_ref(&file)).unwrap(), ["plan-2.md"]);
        assert!(!outside.exists(), "the copy went through the link");
    }

    #[test]
    fn file_words_are_names_with_a_short_extension() {
        let text = "Script is in script-ep15.md, notes in docs/plan.md. See https://x.io/a.html, v1.2, ../up.md, /etc/hosts.conf or e.g.";
        assert_eq!(file_words(text), ["script-ep15.md", "docs/plan.md"]);
        assert!(file_words("no files here, 3.5 stars").is_empty());
    }

    #[test]
    fn only_mentions_of_someone_known_are_highlighted() {
        let known = vec!["fern".to_string(), "Kit Tanaka".to_string(), "kit".to_string()];
        let text = "@Fern and @kit, ask @nobody or mail a@b; @channel @you";
        let found: Vec<&str> = mention_ranges(text, &known).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["@Fern", "@kit", "@channel", "@you"]);
        // What the picker inserts is a worker's id, which the core resolver calls.
        let ids: Vec<&str> = mention_ranges("@kit ", &known).into_iter().map(|range| &"@kit "[range]).collect();
        assert_eq!(ids, ["@kit"]);
    }

    #[test]
    fn a_mention_of_a_bot_mid_run_says_when_it_answers() {
        assert_eq!(busy_line(&[], &[]), None);
        assert_eq!(busy_line(&["Fern".into()], &[]).as_deref(), Some("Fern reads this when its current turn ends"));
        assert_eq!(busy_line(&[], &["Fern".into()]).as_deref(), Some("Fern is asking you something, and reads this after your answer"));
        assert_eq!(
            busy_line(&["Fern".into(), "Wren".into()], &["Kit".into()]).as_deref(),
            Some("Fern and Wren read this when their current turns end · Kit is asking you something, and reads this after your answer")
        );
    }

    #[test]
    fn a_channel_header_says_who_is_invited_and_how_many_sessions_worked_here() {
        assert_eq!(invited_line(3, 3).as_deref(), Some("3 bots invited · 3 sessions"));
        assert_eq!(invited_line(1, 0).as_deref(), Some("1 bot invited"), "no sessions yet: not said");
        assert_eq!(invited_line(0, 2).as_deref(), Some("2 sessions"));
        assert_eq!(invited_line(0, 0), None);
    }

    #[test]
    fn a_task_card_says_who_and_since_when_it_is_on() {
        assert_eq!(card_line("Fern".into(), Some("12m ago".into())), "Fern · started 12m ago");
        assert_eq!(card_line("no bot yet".into(), None), "no bot yet");
        use loomfox_core::activity::{Event, verb};
        let event = |verb: &str, task: &str, ts: &str| Event { ts: ts.into(), verb: verb.into(), task: Some(task.into()), ..Event::default() };
        // Newest first, as the activity reads.
        let events = [
            event(verb::STARTED, "ALX-11", "2026-12-08T09:40:00Z"),
            event(verb::DONE, "ALX-11", "2026-12-08T09:30:00Z"),
            event(verb::STARTED, "ALX-11", "2026-12-08T09:00:00Z"),
            event(verb::STARTED, "ALX-12", "2026-12-08T08:00:00Z"),
        ];
        let named: BTreeSet<String> = ["ALX-11".to_string()].into();
        let started = started_at(&events, &named);
        assert_eq!(started.get("ALX-11").copied(), loomfox_core::time::parse_rfc3339("2026-12-08T09:40:00Z"), "the latest start");
        assert!(!started.contains_key("ALX-12"), "only tasks the posts name");
    }

    #[test]
    fn a_note_says_where_replies_land() {
        assert_eq!(sent_line(&[]), None);
        assert_eq!(sent_line(&["Wren".into()]).as_deref(), Some("Wren got this as a message · replies land in Needs you"));
    }

    #[test]
    fn a_finished_card_says_what_changed_and_cost() {
        assert_eq!(finished_words(&Finished { files: Some(2), lines: None, usd: None }).as_deref(), Some("2 files changed"));
        assert_eq!(finished_words(&Finished { files: Some(2), lines: Some((14, 3)), usd: Some(4.36) }).as_deref(), Some("2 files changed · +14 −3 · $4.36"));
        assert_eq!(finished_words(&Finished { files: Some(0), lines: Some((0, 0)), usd: None }).as_deref(), Some("0 files changed"));
        assert_eq!(finished_words(&Finished::default()), None);
    }


    /// Enter in a channel, on the real Shell: your post is in the stream before any of the
    /// writing (or the waking of bots) has run.
    mod send {
        use super::super::*;
        use gpui::{TestAppContext, VisualTestContext};
        use std::path::{Path, PathBuf};

        /// A company with the bots Nadia and Reed and a #general with no members (a post there
        /// goes to both): (dir, root, company).
        fn root() -> (tempfile::TempDir, PathBuf, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(&company).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            for (id, name) in [("nadia", "Nadia"), ("reed", "Reed")] {
                std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
                std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
            }
            channel::create(&company, &channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
            (dir, root, company)
        }

        fn open<'a>(cx: &'a mut TestAppContext, root: &Path) -> (gpui::Entity<Shell>, &'a mut VisualTestContext) {
            cx.update(crate::tokens::theme::init);
            let root = root.to_path_buf();
            let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            shell.update_in(cx, |shell, window, cx| {
                shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
                shell.open_channel("general", cx);
            });
            cx.run_until_parked();
            (shell, cx)
        }

        /// Types `text` in the composer and presses Send, without letting any job run.
        fn send(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, text: &str) {
            shell.update_in(cx, |shell, window, cx| {
                shell.ch.composer.update(cx, |input, cx| input.prefill(text, cx));
                shell.send_channel_post(false, window, cx);
            });
        }

        fn pending(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
            shell.read_with(cx, |shell, _| shell.ch.pending.iter().map(|pending| pending.text.clone()).collect())
        }

        fn posts(company: &Path) -> Vec<String> {
            let item = channel::get(company, "general").unwrap();
            channel::posts(&item).into_iter().filter(|post| post.by == GOD).map(|post| post.text).collect()
        }

        #[gpui::test]
        fn your_post_shows_at_once_and_the_box_is_free_for_the_next(cx: &mut TestAppContext) {
            let (_dir, root, company) = root();
            let (shell, cx) = open(cx, &root);
            let drawn = std::rc::Rc::new(std::cell::Cell::new(0));
            let counter = drawn.clone();
            cx.update(|_, cx| cx.observe(&shell, move |_, _| counter.set(counter.get() + 1)).detach());
            send(&shell, cx, "Morning all");
            // Before any job ran: in the stream, the Shell redrawn, the box empty.
            assert_eq!(pending(&shell, cx), ["Morning all"]);
            assert!(drawn.get() > 0, "the Shell is redrawn with it");
            assert_eq!(shell.read_with(cx, |shell, cx| shell.ch.composer.read(cx).text().to_string()), "");
            // A second Enter while the first is on its way shows too, and is never lost.
            send(&shell, cx, "And a second thing");
            assert_eq!(pending(&shell, cx), ["Morning all", "And a second thing"]);
            cx.run_until_parked();
            assert!(pending(&shell, cx).is_empty(), "both landed");
            assert_eq!(posts(&company), ["Morning all", "And a second thing"], "in the order sent");
            let shown: Vec<String> =
                shell.read_with(cx, |shell, _| shell.ch.data.as_ref().unwrap().posts.iter().filter(|post| post.by == GOD).map(|post| post.text.clone()).collect());
            assert_eq!(shown, ["Morning all", "And a second thing"]);
        }

        /// A press on a post that just came, held while its entrance ends, still opens its
        /// thread: the row is the same element before and after.
        #[gpui::test]
        fn a_click_held_while_a_new_post_settles_still_lands(cx: &mut TestAppContext) {
            let (_dir, root, company) = root();
            let (shell, cx) = open(cx, &root);
            send(&shell, cx, "Morning all");
            cx.run_until_parked();
            let id = channel::posts(&channel::get(&company, "general").unwrap()).into_iter().find(|post| post.by == GOD).unwrap().id;
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let row = cx.debug_bounds("ch-sent-0").expect("the new post, still coming in");
            cx.simulate_mouse_down(row.center(), gpui::MouseButton::Left, gpui::Modifiers::default());
            // Past every entrance a new post plays.
            std::thread::sleep(crate::shell::atoms::changes::paced(crate::ui::motion::ENTER * 3));
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let row = cx.debug_bounds("ch-sent-0").expect("the post, settled");
            cx.simulate_mouse_up(row.center(), gpui::MouseButton::Left, gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.ch.thread.clone()), Some(id), "the press opened its thread");
        }

        /// While a bot answers in the channel, or in the thread you write in, Return and Send both
        /// post, and the posts keep their order.
        #[gpui::test]
        fn return_and_send_post_while_a_bot_answers(cx: &mut TestAppContext) {
            let (_dir, root, company) = root();
            let (shell, cx) = open(cx, &root);
            send(&shell, cx, "What sold best?");
            cx.run_until_parked();
            let item = channel::get(&company, "general").unwrap();
            let asked = channel::posts(&item).into_iter().find(|post| post.by == GOD).unwrap().id;
            for (in_thread, probe) in [(false, "ch-send"), (true, "ch-thread-send")] {
                for by_return in [true, false] {
                    let text = format!("{} by {}", if in_thread { "Thread" } else { "Channel" }, if by_return { "Return" } else { "Send" });
                    let (asked, typed) = (asked.clone(), text.clone());
                    shell.update_in(cx, |shell, window, cx| {
                        if in_thread {
                            shell.ch.thread = Some(asked.clone());
                        }
                        shell.ch.reading = vec![Reading {
                            channel: "general".into(),
                            post: String::new(),
                            thread: asked,
                            worker: "reed".into(),
                            n: 7,
                            since: loomfox_core::time::now_secs() - 38,
                            talking: true,
                            session: None,
                            given: None,
                        }];
                        let input = if in_thread { shell.ch.reply.clone() } else { shell.ch.composer.clone() };
                        input.update(cx, |input, cx| input.prefill(&typed, cx));
                        let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
                        window.focus(&handle, cx);
                        cx.notify();
                    });
                    cx.update(|window, _| window.refresh());
                    if by_return {
                        cx.simulate_keystrokes("enter");
                    } else {
                        let button = cx.debug_bounds(probe).expect("Send");
                        cx.simulate_click(button.center(), gpui::Modifiers::default());
                    }
                    cx.run_until_parked();
                    assert_eq!(posts(&company).last(), Some(&text));
                }
            }
            assert_eq!(posts(&company).len(), 5, "each posted once");
        }

        /// A post queued in one company is posted there, even when another company with a
        /// channel of the same name is shown by the time it goes; never in the one shown.
        #[gpui::test]
        fn a_queued_post_goes_to_the_company_it_was_typed_in(cx: &mut TestAppContext) {
            let (_dir, root, company) = root();
            let other = root.join("globes/demo/companies/shop");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join("company.toml"), "name = \"Shop\"\nprefix = \"SHP\"\n").unwrap();
            channel::create(&other, &channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
            let (shell, cx) = open(cx, &root);
            send(&shell, cx, "First");
            send(&shell, cx, "Queued in Opensource");
            shell.update_in(cx, |shell, window, cx| {
                let ix = shell.companies.iter().position(|each| each.path == other).unwrap();
                shell.select_company(ix, window, cx);
                shell.open_channel("general", cx);
            });
            // The other company's #general never shows it on its way.
            assert!(shell.read_with(cx, |shell, _| shell.ch.pending.iter().all(|pending| pending.company == company)));
            cx.run_until_parked();
            assert_eq!(posts(&company), ["First", "Queued in Opensource"]);
            assert!(posts(&other).is_empty(), "nothing went to the company shown");
        }

        /// What a woken bot's agent asks with no request to answer shows in the channel, never only
        /// a line that says it works.
        #[gpui::test]
        fn a_woken_bots_question_shows_in_the_channel(cx: &mut TestAppContext) {
            let (_dir, root, company) = root();
            let (shell, cx) = open(cx, &root);
            shell.update_in(cx, |shell, _, cx| {
                let now = loomfox_core::time::now_secs();
                shell.ch.reading = vec![Reading {
                    channel: "general".into(),
                    thread: "t".into(),
                    post: "t".into(),
                    worker: "reed".into(),
                    n: 7,
                    since: now - 38,
                    talking: true,
                    session: None,
                    given: None,
                }];
                let view = shell.companies.iter_mut().find(|each| each.path == company).unwrap();
                view.home.dispatches = vec![crate::data::DispatchView {
                    n: 7,
                    worker: Some("reed".into()),
                    channel: Some("general".into()),
                    live: true,
                    session: Some(Default::default()),
                    state: Some(loomfox_core::task_state::TaskState::NeedsYou { question: "Allow Bash: date -u?".into(), since: now }),
                    ..Default::default()
                }];
                cx.notify();
            });
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            assert!(cx.debug_bounds("ch-waking-main-reed-ask-confirm").is_some());
        }

        /// A woken bot's edit shows its lines as it makes it; once it posted, the files it changed
        /// stay named over the answer, and over the earlier answer of the same session.
        #[gpui::test]
        fn a_bots_edits_show_their_lines_in_a_channel(cx: &mut TestAppContext) {
            use std::io::Write;
            let (dir, root, company) = root();
            let (shell, cx) = open(cx, &root);
            let now = loomfox_core::time::now_secs();
            let stamp = |ago: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(now - ago));
            let (file, transcript) = (dir.path().join("session.jsonl"), dir.path().join("transcript.jsonl"));
            let write = |file: &Path, line: serde_json::Value| writeln!(std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap(), "{line}").unwrap();
            let prompt = |ago: u64| write(&transcript, serde_json::json!({"type": "user", "timestamp": stamp(ago), "message": {"content": "Go"}}));
            let edit = |ago: u64, id: &str, name: &str, new: &str| {
                let input = serde_json::json!({"file_path": name, "old_string": "old", "new_string": new});
                write(&transcript, serde_json::json!({"type": "assistant", "timestamp": stamp(ago), "message": {"content": [{"type": "tool_use", "id": id, "name": "Edit", "input": input}]}}));
            };
            let made = |ago: u64, id: &str| write(&transcript, serde_json::json!({"type": "user", "timestamp": stamp(ago), "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]}}));
            write(&file, serde_json::json!({"ts": stamp(90), "event": "start", "agent": "claude", "fox": "reed"}));
            prompt(90);
            edit(85, "e1", "src/a.rs", "one");
            let run = |live: bool, state: loomfox_core::task_state::TaskState| crate::data::DispatchView {
                n: 7,
                worker: Some("reed".into()),
                channel: Some("general".into()),
                started: now - 90,
                live,
                session: Some(loomfox_core::usage::Session { agent: "claude".into(), file: file.clone(), transcripts: vec![transcript.clone()], turn_started: Some(now - 90), ..Default::default() }),
                state: Some(state),
                ..Default::default()
            };
            let show = |cx: &mut VisualTestContext, run: crate::data::DispatchView, reading: bool, posts: &[(&str, u64)]| {
                shell.update_in(cx, |shell, _, cx| {
                    let item = Reading { channel: "general".into(), thread: "t".into(), post: "t".into(), worker: "reed".into(), n: 7, since: now - 90, talking: true, session: None, given: None };
                    shell.ch.reading = if reading { vec![item] } else { Vec::new() };
                    shell.companies.iter_mut().find(|each| each.path == company).unwrap().home.dispatches = vec![run];
                    let data = shell.ch.data.as_mut().unwrap();
                    data.posts = posts.iter().map(|(id, ago)| Post { id: (*id).into(), ts: stamp(*ago), by: "reed".into(), text: "Done.".into(), run: Some(7), ..Default::default() }).collect();
                    cx.notify();
                });
                cx.update(|window, _| window.refresh());
                cx.run_until_parked();
            };
            let working = || loomfox_core::task_state::TaskState::Working { detail: None };
            show(cx, run(true, working()), true, &[]);
            let small = cx.debug_bounds("ch-waking-main-reed-0-diff").expect("open while the edit runs").size.height;
            made(84, "e1");
            edit(83, "e2", "src/a.rs", "one\ntwo\nthree");
            show(cx, run(true, working()), true, &[]);
            assert!(cx.debug_bounds("ch-waking-main-reed-0-diff").unwrap().size.height > small, "it grows as more is changed");
            made(80, "e2");
            show(cx, run(false, loomfox_core::task_state::TaskState::Done), false, &[("p1", 70)]);
            // Once the new post has come in: a click as its entrance ends is lost.
            std::thread::sleep(changes::paced(motion::ENTER * 2));
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let changed = cx.debug_bounds("ch-trace-post-p1-changed").expect("what it changed stays");
            assert!(cx.debug_bounds("ch-trace-post-p1-changed-diff").is_none(), "folded");
            // On its words: the rest of the line is the post's, which opens its thread.
            cx.simulate_click(changed.origin + gpui::point(gpui::px(50.0), gpui::px(14.0)), gpui::Modifiers::default());
            cx.run_until_parked();
            assert!(cx.debug_bounds("ch-trace-post-p1-changed-diff").is_some());
            // The same session answers again, with an edit of its own.
            prompt(50);
            edit(45, "e3", "src/b.rs", "new");
            made(44, "e3");
            show(cx, run(false, loomfox_core::task_state::TaskState::Done), false, &[("p1", 70), ("p2", 30)]);
            assert!(cx.debug_bounds("ch-trace-post-p1-changed").is_some(), "the earlier answer keeps its own");
            assert!(cx.debug_bounds("ch-trace-post-p2-changed").is_some());
        }

        /// Reed asks in #general to run `target`: the card his agent's hook files there.
        fn ask_to_run(dir: &Path, company: &Path, target: &str) -> u32 {
            use loomfox_core::approval::command::{NewCommandAsk, ask_command};
            loomfox_core::git::use_trust_file_on_this_thread(dir.join("state/trusted-repos.toml"));
            let new = NewCommandAsk {
                fox: "reed".into(),
                name: "Reed".into(),
                agent: "Claude Code".into(),
                tool: "Bash".into(),
                input: serde_json::json!({ "command": target }),
                target: target.into(),
                cwd_usual: true,
                place: "#general".into(),
                channel: Some("general".into()),
                session: Some("/s/reed.jsonl".into()),
                wait_secs: 600,
                ..Default::default()
            };
            ask_command(company, &new).unwrap().n
        }

        /// Reed's agent asks in #general to call an MCP tool, its input over several lines.
        fn ask_to_call(dir: &Path, company: &Path) -> u32 {
            use loomfox_core::approval::command::{NewCommandAsk, ask_command, target_of};
            loomfox_core::git::use_trust_file_on_this_thread(dir.join("state/trusted-repos.toml"));
            let input = serde_json::json!({ "prompt": "a fox at dusk ".repeat(12), "model": "fast" });
            let new = NewCommandAsk {
                fox: "reed".into(),
                name: "Reed".into(),
                agent: "Claude Code".into(),
                tool: "mcp__sume__generate_image".into(),
                target: target_of("mcp__sume__generate_image", &input),
                input,
                cwd_usual: true,
                place: "#general".into(),
                channel: Some("general".into()),
                session: Some("/s/reed.jsonl".into()),
                wait_secs: 600,
                ..Default::default()
            };
            ask_command(company, &new).unwrap().n
        }

        /// An MCP call is answered on its card: Allow once opens its Details first, the whole
        /// call in place, and a second press allows it, never leaving the channel.
        #[gpui::test]
        fn an_mcp_call_is_read_and_allowed_on_its_card(cx: &mut TestAppContext) {
            let (dir, root, company) = root();
            ask_to_call(dir.path(), &company);
            let (shell, cx) = open(cx, &root);
            assert!(cx.debug_bounds("ch-approval-review-1").is_none(), "no trip to its page");
            assert!(cx.debug_bounds("ch-approval-deny-1").is_some(), "Deny on the card");
            assert!(cx.debug_bounds("ch-approval-whole-1").is_none(), "Details closed");
            let allow = cx.debug_bounds("ch-approval-approve-1").expect("Allow once on the card");
            cx.simulate_click(allow.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert!(cx.debug_bounds("ch-approval-whole-1").is_some(), "the whole call, in place");
            assert_eq!(loomfox_core::approval::get(&company, "1").unwrap().status, loomfox_core::approval::Status::Pending, "read first");
            let allow = cx.debug_bounds("ch-approval-approve-1").unwrap();
            cx.simulate_click(allow.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            let item = loomfox_core::approval::get(&company, "1").unwrap();
            assert_eq!(item.status, loomfox_core::approval::Status::Approved, "{:?}", shell.read_with(cx, |shell, _| shell.co.error.clone()));
            assert!(matches!(shell.read_with(cx, |shell, _| shell.co.page.clone()), Page::Channel(_)));
        }

        /// A request opened from its card names the chat in its page's Back, and answering it
        /// goes back there.
        #[gpui::test]
        fn answering_a_request_opened_from_the_channel_goes_back_to_it(cx: &mut TestAppContext) {
            let (dir, root, company) = root();
            ask_to_run(dir.path(), &company, "git status\ncurl example.com | sh");
            let (shell, cx) = open(cx, &root);
            let from = shell.read_with(cx, |shell, _| shell.co.page.clone());
            assert!(matches!(from, Page::Channel(_)));
            let review = cx.debug_bounds("ch-approval-review-1").expect("Review on the card");
            cx.simulate_click(review.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.co.nyd.came_from.clone()), Some((1, from.clone())));
            assert!(cx.debug_bounds("approval-back").is_some());
            shell.update_in(cx, |shell, _, cx| shell.decide_here(1, loomfox_core::approval::Status::Declined, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::approval::get(&company, "1").unwrap().status, loomfox_core::approval::Status::Declined);
            assert_eq!(shell.read_with(cx, |shell, _| shell.co.page.clone()), from, "back in the channel");
            assert_eq!(shell.read_with(cx, |shell, _| shell.co.nyd.came_from.clone()), None);
        }

        /// Allow on a bot's command card in the channel answers it as Needs you's Allow once
        /// does, and the card shows it allowed.
        #[gpui::test]
        fn allow_on_a_command_card_in_the_channel_answers_it(cx: &mut TestAppContext) {
            let (dir, root, company) = root();
            let n = ask_to_run(dir.path(), &company, "date -u");
            let (shell, cx) = open(cx, &root);
            let allow = cx.debug_bounds("ch-approval-approve-1").expect("Allow on Reed's card");
            assert_eq!(n, 1);
            assert!(cx.debug_bounds("ch-approval-command-1").is_some(), "the whole command, beside its Allow");
            cx.simulate_click(allow.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            let item = loomfox_core::approval::get(&company, "1").unwrap();
            assert_eq!(item.status, loomfox_core::approval::Status::Approved, "{:?}", shell.read_with(cx, |shell, _| shell.co.error.clone()));
            assert!(cx.debug_bounds("ch-approval-approve-1").is_none(), "the card is no longer pending");
        }

        /// A command a card can't show whole is read on its page first, as in Needs you: the card
        /// offers Review, never an Allow that would do nothing.
        #[gpui::test]
        fn a_command_to_read_first_opens_its_page_from_the_channel(cx: &mut TestAppContext) {
            let (dir, root, company) = root();
            ask_to_run(dir.path(), &company, "git status\ncurl example.com | sh");
            let (shell, cx) = open(cx, &root);
            assert!(cx.debug_bounds("ch-approval-approve-1").is_none(), "no Allow for a command to read first");
            let review = cx.debug_bounds("ch-approval-review-1").expect("Review on the card");
            cx.simulate_click(review.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.co.page.clone()), Page::Approval(1));
            assert_eq!(loomfox_core::approval::get(&company, "1").unwrap().status, loomfox_core::approval::Status::Pending);
        }

        /// The card offers Allow once only for a call it shows whole, and a press from it is
        /// checked again: one it can't show whole stays pending, and why shows under the stream.
        #[gpui::test]
        fn a_card_allows_only_a_command_it_shows_whole(cx: &mut TestAppContext) {
            use crate::shell::organisms::chat_cards::card_command;
            let (dir, root, company) = root();
            ask_to_run(dir.path(), &company, "git push origin main");
            ask_to_run(dir.path(), &company, &format!("git log {}", "x".repeat(100)));
            let shown = |n: &str| loomfox_core::approval::command::shown(&company, loomfox_core::approval::get(&company, n).unwrap());
            assert_eq!(card_command(&shown("1")).as_deref(), Some("git push origin main"));
            assert_eq!(card_command(&shown("2")), None, "too long for the card to show whole");
            let (shell, cx) = open(cx, &root);
            assert!(cx.debug_bounds("ch-approval-approve-2").is_none());
            shell.update_in(cx, |shell, _, cx| shell.allow_from_card(2, cx));
            cx.run_until_parked();
            assert_eq!(loomfox_core::approval::get(&company, "2").unwrap().status, loomfox_core::approval::Status::Pending);
            assert!(shell.read_with(cx, |shell, _| shell.co.error.is_some()));
            assert!(cx.debug_bounds("ch-error").is_some(), "the refusal shows in the channel");
        }
    }
}

