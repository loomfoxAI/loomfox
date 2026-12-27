//! Needs you's reply page: a bot's message to you, with what it is about. Its header (who, what
//! they did, how long ago, where it stands), the approval it answers in a line of its own with
//! the whole title ("You approved … at 06:50", Open approval), the plan step it belongs to, the
//! message, the task it names as a live card, and a composer: ⇧↵ breaks the line, ↵ or ⌘↵
//! sends, E is "Got it, no reply". Beside it, the bot's card and the message's details.
//!
//! A reply goes the way `loomfox reply` sends one (to the run that wrote, else to the bot's box)
//! and is kept in your DM with the bot; the bot is reached as a decision reaches it: typed in at
//! its idle prompt, or woken with it. The page then shows your reply under the bot's with how it
//! got there, and Next goes on. ‹ › and J / K step through everything waiting on you.
//!
//! Home's Needs you row opens the same message in place (`home_reply_row`), with a small
//! composer and Open ↗ to this page.

use std::cell::Cell;
use std::collections::HashMap;

use gpui::{AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, HighlightStyle, SharedString, StyledText, Window, div, prelude::*, px};
use loomfox_core::approval::{Approval, Status};
use loomfox_core::mail::{Kind as MailKind, Mail};

use crate::data::{CompanyView, TaskRow, Turn, WorktreeRow};
use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::molecules::foxes::{fox_badge, you_avatar};
use crate::shell::molecules::task_state::glyph_badge;
use crate::shell::pages::approval_detail::{clock, heading, kv, kv_row, link_text, linked_task, neighbour, rule, step_order};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, error_line, mail_sender, probed_wide, quiet};
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CHEVRON_LEFT, CHEVRON_RIGHT, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::TextInput;
use crate::ui::kbd::Kbd;

/// Something waiting on you that ‹ › and J / K step through: an approval or a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum NeedItem {
    Approval(u32),
    Mail(String),
}

impl NeedItem {
    pub(in crate::shell) fn page(&self) -> Page {
        match self {
            NeedItem::Approval(n) => Page::Approval(*n),
            NeedItem::Mail(id) => Page::Reply(id.clone()),
        }
    }
}

/// What ‹ › and J / K step through: the approvals waiting on you (oldest first), then the
/// messages waiting on you, as Needs you lists them. The one shown keeps its place once
/// answered or decided, so Next goes on from it.
pub(in crate::shell) fn needs_order(company: &CompanyView, current: &NeedItem, now: u64) -> Vec<NeedItem> {
    let shown = match current {
        NeedItem::Approval(n) => *n,
        NeedItem::Mail(_) => 0,
    };
    let mut order: Vec<NeedItem> = step_order(&company.home.approvals, shown, now).into_iter().map(NeedItem::Approval).collect();
    // A message you just answered (now read) keeps its place before the ones still waiting,
    // so Next goes on to them.
    if let NeedItem::Mail(id) = current
        && !company.home.mail.iter().any(|mail| mail.id == *id)
        && company.home.read_mail.iter().any(|mail| mail.id == *id)
    {
        order.push(current.clone());
    }
    order.extend(company.home.mail.iter().filter(|mail| !answers_question(company, mail)).map(|mail| NeedItem::Mail(mail.id.clone())));
    order
}

/// A bot's plain reply to a question you asked on an approval: it is kept with the approval
/// (whose row shows it), never a message of its own.
pub(in crate::shell) fn answers_question(company: &CompanyView, mail: &Mail) -> bool {
    loomfox_core::needs::answers_question(&company.home.approvals, mail)
}

/// A bot's turn now, from its runs' sessions (#121's [`crate::data::DispatchView::turn`]):
/// Working when one is mid-turn, else the latest that asks or worked.
pub(in crate::shell) fn bot_turn(company: &CompanyView, fox: &str) -> Turn {
    let turns: Vec<Turn> = company.home.dispatches.iter().filter(|run| run.worker.as_deref() == Some(fox)).map(crate::shell::organisms::run_trace::turn_of).collect();
    turns
        .iter()
        .copied()
        .find(|turn| matches!(turn, Turn::Working { .. }))
        .or_else(|| turns.iter().copied().find(|turn| *turn == Turn::Asking))
        .unwrap_or(Turn::Nothing)
}

/// How mail of yours reached a bot, in words under it.
pub(in crate::shell) fn reached_words(name: &str, reached: &crate::host::decided::Reached) -> String {
    use crate::host::decided::Reached;
    match reached {
        Reached::Typed => t!("task.reads_now", name = name).into_owned(),
        Reached::Asks => t!("task.after_answer", name = name).into_owned(),
        Reached::Woken(_) => format!("{name} was woken to read it"),
        Reached::AtTurnEnd => format!("{name} gets it when its turn ends"),
        Reached::AfterDraft => format!("{name} gets it once you send or clear what you typed in its session"),
        Reached::Waits(why) => format!("{name} reads it at its next run ({why})"),
    }
}

/// The reply page's own state.
#[derive(Default)]
pub(in crate::shell) struct ReplyUi {
    /// The page's focus: J / K, E and Esc when the composer isn't being typed in.
    pub focus: Option<FocusHandle>,
    /// Focus the composer on the next draw (the page was just opened).
    pub focus_next: Cell<bool>,
    /// The composer, for the message by its id (the page's, or Home's row opened in place).
    pub input: Option<(String, Entity<TextInput>)>,
    /// Replies sent from here, by the message they answer: shown under it, with how they got
    /// there.
    pub sent: HashMap<String, SentReply>,
    /// Messages marked "Got it, no reply" here.
    pub read: Vec<String>,
    /// Home's Needs you row opened in place, by message id. It stays open after you send,
    /// showing your reply, until you close it.
    pub home_open: Option<String>,
    /// Where the opened row last stood in Home's Needs you, so it keeps its place once sent.
    pub home_at: Cell<usize>,
    /// Scroll Home so the opened row's box shows (set when a row opens).
    pub home_reveal: Cell<bool>,
    /// Home's scroll, for that.
    pub home_scroll: gpui::ScrollHandle,
    /// Files held in the composer, to go with the reply.
    pub files: Vec<std::path::PathBuf>,
    /// The composer's + menu is open.
    pub attach_menu: bool,
}

/// Your reply, as sent from the page.
#[derive(Clone, Debug)]
pub(in crate::shell) struct SentReply {
    pub text: String,
    pub at: u64,
    /// How it reached the bot; None while Loomfox is still reaching it.
    pub reached: Option<String>,
}

/// What a message is about: the approval it answers (and the question, when it answers one),
/// and the task it names.
pub(in crate::shell) struct MailContext<'a> {
    pub approval: Option<&'a Approval>,
    pub question: Option<usize>,
    pub task: Option<(&'a str, &'a WorktreeRow, &'a TaskRow)>,
}

/// [`MailContext`] for `mail`. The task is the one the approval links, else the one the mail
/// names (its `task`, a short id in its words, or "task 1 in forge"), else, for a step you
/// approved, the task whose title is the step's.
pub(in crate::shell) fn mail_context<'a>(company: &'a CompanyView, mail: &Mail) -> MailContext<'a> {
    let (approval, question) = match loomfox_core::approval::about_mail(&company.home.approvals, mail) {
        Some((item, question)) => (Some(item), question),
        None => (None, None),
    };
    let by_key = |found: Option<(String, &TaskRow)>| found.and_then(|(project, task)| row_of(company, &project, &task.key));
    let task = approval
        .and_then(|item| by_key(linked_task(company, item)))
        .or_else(|| mail.task.as_deref().and_then(|id| task_by_name(company, id)))
        .or_else(|| task_named_in(company, &mail.body))
        .or_else(|| approval.filter(|item| item.status == Status::Approved).and_then(|item| task_titled(company, item)));
    MailContext { approval, question, task }
}

/// The task row of `key` in project `project`.
fn row_of<'a>(company: &'a CompanyView, project: &str, key: &str) -> Option<(&'a str, &'a WorktreeRow, &'a TaskRow)> {
    company.task_rows().find_map(|row| {
        let task = row.task.as_ref()?;
        let id = company.projects.get(row.project)?.id.as_str();
        (id == project && task.key == key).then_some((id, row, task))
    })
}

/// A task by its short id (`OPN-1`) or key, over every project.
fn task_by_name<'a>(company: &'a CompanyView, name: &str) -> Option<(&'a str, &'a WorktreeRow, &'a TaskRow)> {
    company.task_rows().find_map(|row| {
        let task = row.task.as_ref()?;
        let named = task.id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(name)) || task.key == name;
        let id = company.projects.get(row.project)?.id.as_str();
        named.then_some((id, row, task))
    })
}

/// The task a bot's words name: a short id (`OPN-1`), or "task 1 in forge" (a task's number in
/// a project, by its id or name).
fn task_named_in<'a>(company: &'a CompanyView, text: &str) -> Option<(&'a str, &'a WorktreeRow, &'a TaskRow)> {
    let words: Vec<&str> = text.split(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '_')).filter(|word| !word.is_empty()).collect();
    if let Some(found) = words.iter().filter(|word| word.contains('-')).find_map(|word| {
        company.task_rows().find_map(|row| {
            let task = row.task.as_ref()?;
            let id = company.projects.get(row.project)?.id.as_str();
            task.id.as_deref().is_some_and(|short| short.eq_ignore_ascii_case(word)).then_some((id, row, task))
        })
    }) {
        return Some(found);
    }
    words.windows(4).find_map(|four| {
        let [task_word, n, in_word, project] = four else { return None };
        if !task_word.eq_ignore_ascii_case("task") || !in_word.eq_ignore_ascii_case("in") {
            return None;
        }
        let n: u32 = n.parse().ok()?;
        company.task_rows().find_map(|row| {
            let task = row.task.as_ref()?;
            let place = company.projects.get(row.project)?;
            let here = place.id.eq_ignore_ascii_case(project) || place.name.eq_ignore_ascii_case(project);
            (here && task.n == Some(n)).then_some((place.id.as_str(), row, task))
        })
    })
}

/// The task a step became when the one who asked made it by hand: its title is the step's
/// (an approval's title can be cut short, so the task's may go on past it).
fn task_titled<'a>(company: &'a CompanyView, item: &Approval) -> Option<(&'a str, &'a WorktreeRow, &'a TaskRow)> {
    let title = loomfox_core::decided::task_title(item);
    if title.is_empty() {
        return None;
    }
    company.task_rows().find_map(|row| {
        let task = row.task.as_ref()?;
        let id = company.projects.get(row.project)?.id.as_str();
        task.title.starts_with(&title).then_some((id, row, task))
    })
}

/// An approval's whole title: its heading, or its task's title when that goes on past it (a
/// kickoff can file a step's title cut short; the task it became keeps all of it).
pub(in crate::shell) fn full_title(item: &Approval, task: Option<&TaskRow>) -> String {
    let heading = heading(item);
    match task {
        Some(task) if task.title.len() > heading.len() && task.title.starts_with(heading) => task.title.clone(),
        _ => heading.to_string(),
    }
}

/// What the page's top bar calls a message: "Reply from Reed".
fn kind_title(mail: &Mail) -> &'static str {
    match mail.kind {
        MailKind::Reply => "Reply",
        MailKind::Question => "Question",
        MailKind::Done => "Report",
        MailKind::Message => "Message",
    }
}

/// What the sender did, after their name: "replied to your approval".
fn did_words(mail: &Mail, about_approval: bool) -> &'static str {
    match mail.kind {
        MailKind::Reply if about_approval => "replied to your approval",
        MailKind::Reply => "replied to you",
        MailKind::Question => "asks you",
        MailKind::Done => "finished",
        MailKind::Message if about_approval => "wrote about your approval",
        MailKind::Message => "wrote to you",
    }
}

/// The line that says what a message answers: "You approved <title> at 06:50", with the
/// title's place in the text (for its weight).
pub(in crate::shell) fn context_words(item: &Approval, title: &str, question: Option<usize>, now: u64) -> (String, std::ops::Range<usize>) {
    let at = item.decided_at.as_deref().and_then(loomfox_core::time::parse_rfc3339).map(|at| format!(" at {}", clock(at, now))).unwrap_or_default();
    let (before, after) = match (item.status, question.and_then(|ix| item.questions.get(ix))) {
        (_, Some(asked)) => ("You asked about ".to_string(), format!(": {}", asked.text)),
        (Status::Approved, _) => ("You approved ".to_string(), at),
        (Status::ChangesRequested, _) => (
            "You asked for changes on ".to_string(),
            item.decision_note.as_deref().map(|note| format!(": {note}")).unwrap_or(at),
        ),
        (Status::Declined, _) => ("You declined ".to_string(), at),
        (Status::Pending | Status::Snoozed, _) => ("Waiting for you: ".to_string(), String::new()),
    };
    let start = before.len();
    (format!("{before}{title}{after}"), start..start + title.len())
}

/// The row of a Needs you list for a message about an approval: "Reed replied about: <the
/// whole step title>", never the mail's "Re: Approval #5: Start: …" subject.
pub(in crate::shell) fn row_title(company: &CompanyView, mail: &Mail, who: &str) -> Option<String> {
    let context = mail_context(company, mail);
    let item = context.approval?;
    let title = full_title(item, context.task.map(|(_, _, task)| task));
    Some(match mail.kind {
        MailKind::Question => format!("{who} asks about: {title}"),
        MailKind::Done => format!("{who} finished: {title}"),
        _ => format!("{who} replied about: {title}"),
    })
}

impl Shell {
    /// A message to you by id: waiting, or read (once answered it is read, and the page still
    /// shows it with your reply).
    pub(in crate::shell) fn mail_by_id<'a>(company: &'a CompanyView, id: &str) -> Option<&'a Mail> {
        company.home.mail.iter().chain(company.home.read_mail.iter()).find(|mail| mail.id == id)
    }

    /// The bot a message is from (by its run, else its box), when it is a bot of the company.
    pub(in crate::shell) fn mail_bot<'a>(company: &'a CompanyView, mail: &Mail) -> Option<&'a crate::data::FoxView> {
        let id = match mail.from.strip_prefix("dispatch:").and_then(|n| n.parse::<u32>().ok()) {
            Some(n) => company.home.dispatches.iter().find(|run| run.n == n).and_then(|run| run.worker.clone()),
            None => mail.from.strip_prefix("worker:").map(str::to_string),
        };
        id.and_then(|id| company.profile(&id)).or_else(|| company.profiles.iter().find(|fox| fox.name == mail.from_name))
    }

    /// Opens message `id`'s page: a fresh composer for it, focused.
    pub(in crate::shell) fn open_reply(&mut self, id: &str, cx: &mut Context<Self>) {
        let who = self.current_company().and_then(|company| Self::mail_by_id(company, id)).map(mail_sender).unwrap_or_else(|| "them".into());
        self.reply_input(id, &who, cx);
        self.rp.focus_next.set(true);
    }

    /// The composer for message `id`, made fresh when it was another's.
    pub(in crate::shell) fn reply_input(&mut self, id: &str, who: &str, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some((at, input)) = &self.rp.input
            && at == id
        {
            return input.clone();
        }
        let placeholder = format!("Reply to {who}");
        let input = cx.new(|cx| TextInput::new(cx).multi_line(2).bare().placeholder(placeholder));
        self.rp.input = Some((id.to_string(), input.clone()));
        self.rp.files.clear();
        self.rp.attach_menu = false;
        input
    }

    /// The keys every box shares ([`attachments::box_key`]) in a reply's composer: ↵ / ⌘↵ send,
    /// ⌘V with a picture and ⌘U attach. Whether one was handled.
    fn reply_box_key(&mut self, id: &str, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::shell::molecules::attachments::{self, BoxKey};
        let Some((composing, typing)) = self.rp.input.as_ref().map(|(_, input)| (input.read(cx).is_composing(), input.read(cx).is_focused(window))) else { return false };
        match attachments::box_key(&event.keystroke, composing, typing, event.keystroke.modifiers.secondary(cx)) {
            Some(BoxKey::Send) if !self.rp.sent.contains_key(id) => self.send_reply(id, cx),
            Some(BoxKey::PastePicture) => match attachments::clipboard_picture(cx) {
                Some(Ok(path)) => self.reply_hold(vec![path], cx),
                Some(Err(error)) => self.co.error = Some(error),
                None => return false,
            },
            Some(BoxKey::Attach) => self.reply_pick(cx),
            _ => return false,
        }
        true
    }

    /// Holds files in the reply's composer, each once.
    fn reply_hold(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        crate::shell::molecules::attachments::add_unique(&mut self.rp.files, paths);
        cx.notify();
    }

    /// + in the reply's composer: pick files to send with it.
    fn reply_pick(&mut self, cx: &mut Context<Self>) {
        self.rp.attach_menu = false;
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            self.reply_hold(std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty()).collect(), cx);
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.reply_hold(paths, cx));
        })
        .detach();
    }

    /// Screenshot in the + menu: the system's selection tool, the picture held in the composer.
    fn reply_screenshot(&mut self, cx: &mut Context<Self>) {
        self.rp.attach_menu = false;
        let job = cx.background_executor().spawn(async { crate::shell::molecules::attachments::capture_screen() });
        cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| match found {
                Ok(Some(path)) => this.reply_hold(vec![path], cx),
                Ok(None) => {},
                Err(error) => {
                    this.co.error = Some(error);
                    cx.notify();
                },
            });
        })
        .detach();
    }

    /// The composer takes focus when the page was just opened (from [`Self::companies_mode`]).
    pub(in crate::shell) fn focus_reply(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rp.focus_next.replace(false)
            && let Some((_, input)) = &self.rp.input
        {
            window.focus(&input.focus_handle(cx), cx);
        }
    }

    /// Goes to what waits before or after `current`.
    pub(in crate::shell) fn step_need(&mut self, current: &NeedItem, forward: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let order = needs_order(company, current, loomfox_core::time::now_secs());
        if let Some(next) = neighbour(&order, current, forward) {
            self.go(next.page(), cx);
        }
    }

    fn reply_text(&self, id: &str, cx: &Context<Self>) -> Option<String> {
        let (at, input) = self.rp.input.as_ref()?;
        let text = input.read(cx).text().trim().to_string();
        (at == id && !text.is_empty()).then_some(text)
    }

    fn reply_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.rp.input.as_ref().is_some_and(|(_, input)| input.read(cx).is_focused(window)) || crate::shell::molecules::attachments::typing(window)
    }

    /// Sends your reply to message `id` ([`loomfox_core::decided::reply_from_you`]): it leaves
    /// Needs you, shows under the bot's message, and the bot is reached off the UI thread.
    pub(in crate::shell) fn send_reply(&mut self, id: &str, cx: &mut Context<Self>) {
        let typed = self.reply_text(id, cx);
        if typed.is_none() && self.rp.files.is_empty() {
            self.co.error = Some("Write your reply first.".into());
            cx.notify();
            return;
        }
        let text = typed.unwrap_or_default();
        let Some(company_view) = self.current_company() else { return };
        let path = company_view.path.clone();
        // Attached files go into the DM's folder with the bot; the reply tells it where.
        let held = self.rp.files.clone();
        let folder = match (held.is_empty(), Self::mail_by_id(company_view, id).and_then(|mail| Self::mail_bot(company_view, mail))) {
            (true, _) => None,
            (false, Some(fox)) => Some(loomfox_core::workflow_chat::files_dir(&path, &fox.id)),
            (false, None) => {
                self.co.error = Some("Files can only go to a bot.".to_string());
                cx.notify();
                return;
            },
        };
        // Your reply shows under the message at once, the box empty; it is written (and the
        // bot reached) off the UI thread.
        self.co.error = None;
        self.rp.sent.insert(id.to_string(), SentReply { text: text.clone(), at: loomfox_core::time::now_secs(), reached: None });
        if let Some((_, input)) = &self.rp.input {
            input.update(cx, |input, cx| input.prefill("", cx));
        }
        self.rp.files.clear();
        cx.notify();
        let (mail, said) = (id.to_string(), text.clone());
        let files = held.clone();
        let job = cx.background_spawn(async move {
            let saved = match folder {
                Some(folder) => crate::shell::molecules::attachments::attach_into(&folder, &files)?.into_iter().map(|name| folder.join(name)).collect(),
                None => Vec::new(),
            };
            let company = loomfox_core::Company::open(&path).ok_or_else(|| "The company is gone.".to_string())?;
            let reach = loomfox_core::decided::reply_from_you(&company, &mail, &said, &saved, &crate::shell::live_session_files())?;
            Ok::<_, String>((company, reach))
        });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((company, reach)) => {
                        let id = id.clone();
                        this.reach_bot(company, reach, cx, move |this, words, _| {
                            if let Some(sent) = this.rp.sent.get_mut(&id) {
                                sent.reached = Some(words);
                            }
                        });
                    },
                    Err(error) => {
                        // Not sent: back in the box, to send again.
                        this.rp.sent.remove(&id);
                        if let Some((_, input)) = this.rp.input.as_ref().filter(|(at, input)| *at == id && input.read(cx).text().is_empty()) {
                            input.update(cx, |input, cx| input.prefill(&text, cx));
                            if this.rp.files.is_empty() {
                                this.rp.files = held;
                            }
                        }
                        this.co.error = Some(error);
                    },
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Got it, no reply (E): the message is read and leaves Needs you; Next goes on.
    pub(in crate::shell) fn got_it(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(mail) = self.current_company().and_then(|company| Self::mail_by_id(company, id)).cloned() else { return };
        loomfox_core::mail::mark_read(&mail);
        self.rp.read.push(id.to_string());
        if self.rp.home_open.as_deref() == Some(id) {
            self.rp.home_open = None;
        }
        let here = self.co.page == Page::Reply(id.to_string());
        let next = self.current_company().and_then(|company| {
            let me = NeedItem::Mail(id.to_string());
            neighbour(&needs_order(company, &me, loomfox_core::time::now_secs()), &me, true)
        });
        self.reload(cx);
        if here && let Some(next) = next {
            self.go(next.page(), cx);
        }
        cx.notify();
    }

    /// Reaches the bot mail of yours went to (`reach`) off the UI thread, the way a decision
    /// reaches the one who asked; `done` is given how it got there, in words.
    pub(in crate::shell) fn reach_bot(
        &mut self,
        company: loomfox_core::Company,
        reach: loomfox_core::decided::Reach,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, String, &crate::host::decided::Reached) + 'static,
    ) {
        let pick = reach.fox.as_deref().map(|fox| self.pick_of(fox)).unwrap_or_default();
        self.reach_bot_on(company, reach, None, pick, cx, done);
    }

    /// [`Self::reach_bot`] with the run it wakes started on `agent` (a session's own agent, when
    /// it resumes one), else the bot's, with `pick`'s model and effort.
    pub(in crate::shell) fn reach_bot_on(
        &mut self,
        company: loomfox_core::Company,
        reach: loomfox_core::decided::Reach,
        agent: Option<loomfox_agents::catalog::AgentSpec>,
        pick: crate::shell::organisms::dm_model::Pick,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, String, &crate::host::decided::Reached) + 'static,
    ) {
        let name = reach.fox.as_deref().and_then(|id| company.foxes().into_iter().find(|fox| fox.id == id)).map(|fox| fox.name).unwrap_or_else(|| "The bot".into());
        let job = cx.background_executor().spawn(async move {
            let host = || crate::host::shared().ok_or_else(|| "the session host isn't running".to_string());
            let globe = loomfox_core::worker::globe_of(&company.path).unwrap_or_default();
            let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
            crate::host::decided::reach(host, crate::host::dir().as_deref(), &claude_json, &company, reach, |worker| {
                // A run this wakes starts with the model and effort picked in the box.
                let spec = match &agent {
                    Some(spec) => Ok(spec.clone()),
                    None => crate::host::summon::agent_for(&globe, &company, worker),
                };
                spec.map(|mut spec| {
                    // A bot on Ollama runs its own tag: a model left in the box isn't added.
                    let mut pick = pick.clone();
                    if loomfox_core::ollama::runs_on(&company.path, worker) != Ok(loomfox_core::ollama::RunsOn::Cloud) {
                        pick.model = None;
                    }
                    crate::shell::organisms::dm_model::apply_pick(&mut spec, &pick);
                    spec
                })
            })
        });
        cx.spawn(async move |this, cx| {
            let reached = job.await;
            let _ = this.update(cx, |this, cx| {
                done(this, reached_words(&name, &reached), &reached);
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The page's keys. ↵ (not ⇧↵) and ⌘↵ send from the composer; Esc leaves it. J, K and E
    /// only when it isn't being typed in. While an IME composes (Korean, Japanese…) every key
    /// is the IME's.
    fn reply_key(&mut self, id: &str, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let composing = self.rp.input.as_ref().is_some_and(|(_, input)| input.read(cx).is_composing());
        if composing {
            return;
        }
        if self.reply_box_key(id, event, window, cx) {
            cx.stop_propagation();
            return;
        }
        let keys = &event.keystroke;
        let typing = self.reply_focused(window, cx);
        let sent = self.rp.sent.contains_key(id);
        match keys.key.as_str() {
            "enter" if !sent && (keys.modifiers.platform || (typing && !keys.modifiers.shift && !keys.modifiers.alt && !keys.modifiers.control)) => {
                self.send_reply(id, cx);
            },
            "escape" if typing => {
                if let Some(focus) = &self.rp.focus {
                    window.focus(focus, cx);
                }
                cx.notify();
            },
            key if !typing && !keys.modifiers.modified() => match key {
                "j" => self.step_need(&NeedItem::Mail(id.to_string()), true, cx),
                "k" => self.step_need(&NeedItem::Mail(id.to_string()), false, cx),
                "e" if !sent => self.got_it(id, cx),
                _ => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Message `id`'s page; see the module's comment.
    pub(in crate::shell) fn reply_page(&self, company: &CompanyView, id: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(mail) = Self::mail_by_id(company, id) else {
            return crate::shell::templates::companies::page_scroll("reply-scroll", div().child(quiet("This message is gone.", theme)));
        };
        let now = loomfox_core::time::now_secs();
        let context = mail_context(company, mail);
        let bot = Self::mail_bot(company, mail);
        let who = bot.map(|fox| fox.name.clone()).unwrap_or_else(|| mail_sender(mail));
        let sent = self.rp.sent.get(id).cloned();
        let id_owned = id.to_string();
        let main = div()
            .id("reply-main")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.reply_top_bar(company, mail, &who, now, theme, cx))
            .child(
                crate::ui::scroll_area::ScrollArea::new("reply-scroll").flex_1().min_h_0().child(
                    div()
                        .w_full()
                        .max_w(px(860.0))
                        .px(px(32.0))
                        .pt(px(28.0))
                        .pb(px(24.0))
                        .flex()
                        .flex_col()
                        .gap(px(22.0))
                        .when_some(self.co.error.clone(), |this, error| this.child(error_line(error, theme)))
                        .child(self.reply_header(company, mail, &context, &who, sent.is_some(), now, theme, cx))
                        .children(self.reply_context(company, &context, now, theme, cx))
                        .children(context.approval.and_then(|item| self.approval_plan(company, item, &self.asker_name(company, item), now, theme, cx)))
                        .child(self.reply_message(company, mail, &context, &who, now, theme, cx)),
                ),
            )
            // Your reply stays in sight under the bot's, above where the conversation goes on.
            .child(div().w_full().max_w(px(860.0)).px(px(32.0)).pb(px(24.0)).pt(px(8.0)).flex().flex_col().gap(px(16.0)).children(match &sent {
                Some(sent) => vec![sent_row(sent, &who, now, theme), self.reply_after(company, mail, &who, now, theme, cx)],
                None => vec![self.reply_composer("reply", mail, &who, false, theme, cx)],
            }));
        div()
            .id("reply-page")
            .when_some(self.rp.focus.as_ref(), |this, focus| this.track_focus(focus))
            .capture_key_down(cx.listener({
                let id = id_owned.clone();
                move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "escape") {
                        this.reply_key(&id, event, window, cx);
                    }
                }
            }))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| this.reply_key(&id_owned, event, window, cx)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| {
                // A click on the page (not in the composer) gives its keys back.
                if let Some(focus) = this.rp.focus.clone()
                    && !this.reply_focused(window, cx)
                {
                    window.focus(&focus, cx);
                }
            }))
            .flex_1()
            .min_h_0()
            .flex()
            .child(main)
            .child(self.reply_rail(company, mail, &context, bot, now, theme, cx))
            .into_any_element()
    }

    /// "← Needs you / Reply from Reed", and "1 of 2 ‹ › J / K".
    fn reply_top_bar(&self, company: &CompanyView, mail: &Mail, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let me = NeedItem::Mail(mail.id.clone());
        let order = needs_order(company, &me, now);
        let at = order.iter().position(|each| *each == me).map(|at| at + 1).unwrap_or(0);
        let (back, next) = (neighbour(&order, &me, false), neighbour(&order, &me, true));
        let step = |id: &'static str, glyph: &'static [u8], target: Option<NeedItem>, cx: &mut Context<Self>| {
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
            .child(probed(
                "reply-back",
                link_text("reply-back", "Needs you")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(CHEVRON_LEFT).size(px(14.0)).text_color(theme.foreground))
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Inbox, cx))),
            ))
            .child(div().text_color(theme.muted_foreground).child("/"))
            .child(div().text_color(theme.muted_foreground).child(format!("{} from {who}", kind_title(mail))))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.muted_foreground)
                    .child(probed("reply-position", div().child(format!("{at} of {}", order.len()))))
                    .child(step("reply-prev", CHEVRON_LEFT, back, cx))
                    .child(step("reply-next", CHEVRON_RIGHT, next, cx))
                    .child(div().ml(px(4.0)).text_xs().child("J / K")),
            )
            .into_any_element()
    }

    /// The face, "Reed replied to your approval · 8m ago", and where it stands: Reply for you,
    /// Answered once you replied, Read once you marked it.
    #[allow(clippy::too_many_arguments)]
    fn reply_header(&self, company: &CompanyView, mail: &Mail, context: &MailContext, who: &str, sent: bool, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let bot = Self::mail_bot(company, mail);
        let at = loomfox_core::time::parse_rfc3339(&mail.at);
        let mut line = vec![did_words(mail, context.approval.is_some()).to_string()];
        if let Some(at) = at {
            line.push(loomfox_core::time::ago(at, now));
        }
        let unread = company.home.mail.iter().any(|each| each.id == mail.id);
        let (glyph, word) = match (sent, unread) {
            (true, _) => (Glyph::Done, "Answered"),
            (false, true) => (Glyph::NeedsYou, "Reply for you"),
            (false, false) => (Glyph::Done, "Read"),
        };
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(fox_badge(who, bot.and_then(|fox| fox.portrait.as_ref()), 28.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .flex()
                    .gap(px(4.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(who.to_string()))
                    .child(div().text_color(theme.muted_foreground).child(line.join(" · "))),
            )
            .child(probed("reply-status", glyph_badge(glyph, word, "reply-status", theme, cx)))
            .into_any_element()
    }

    /// What the message answers, in a line: "You approved <the whole title> at 06:50" with Open
    /// approval; nothing for a message about no approval.
    fn reply_context(&self, _company: &CompanyView, context: &MailContext, now: u64, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = context.approval?;
        let title = full_title(item, context.task.map(|(_, _, task)| task));
        let (text, bold) = context_words(item, &title, context.question, now);
        let (glyph, _) = crate::shell::pages::approval_detail::outcome_glyph(item);
        let n = item.n;
        let strong = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(theme.foreground), ..Default::default() };
        Some(probed_wide(
            "reply-context",
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(16.0))
                .py(px(12.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(crate::shell::glyph_mark(glyph, 13.0, "reply-context-mark", theme, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.5))
                        .line_height(px(20.0))
                        .text_color(theme.muted_foreground)
                        .child(StyledText::new(SharedString::from(text)).with_highlights(vec![(bold, strong)])),
                )
                .child(probed(
                    "reply-open-approval",
                    link_text("reply-open-approval", "Open approval").text_size(px(13.0)).on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx))),
                )),
        ))
    }

    /// The bot's message as a chat row ("Reed CEO · 06:50" over its words, as markdown), and
    /// the task it names as a live card under it.
    #[allow(clippy::too_many_arguments)]
    fn reply_message(&self, company: &CompanyView, mail: &Mail, context: &MailContext, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let bot = Self::mail_bot(company, mail);
        let role = bot.and_then(|fox| fox.role.clone()).filter(|role| !role.is_empty()).map(|role| crate::shell::organisms::workflow_chat::role_label(&role));
        let at = loomfox_core::time::parse_rfc3339(&mail.at).map(|at| clock(at, now));
        let meta = [role, at].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        // As in a channel: Markdown, its mentions, task ids and links clickable, its words selectable.
        let key = format!("reply-body-{}", mail.id);
        let words = self.chat_text(&key, mail.body.trim(), Some(company), theme, cx);
        let words = crate::shell::organisms::selectable_text::area(&self.ch.select, key, words, cx);
        probed_wide(
            "reply-message",
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(fox_badge(who, bot.and_then(|fox| fox.portrait.as_ref()), 36.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.0))
                                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(who.to_string()))
                                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(meta)),
                        )
                        .child(div().text_size(px(15.5)).line_height(px(24.0)).child(words))
                        .children(context.task.map(|(project, row, task)| div().pt(px(6.0)).child(self.task_card("reply-task", company, project, row, task, now, theme, cx)))),
                ),
        )
    }

    /// A task as a live card: its id, title, who has it, on what agent and what it does now
    /// ("working for 6m", from its session's turn), with its state. It opens the task.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn task_card(&self, probe: &'static str, company: &CompanyView, project: &str, row: &WorktreeRow, task: &TaskRow, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // The live state every other view of this task shows (row_state), and its session.
        let state = crate::shell::organisms::home_work::row_state(company, task, now);
        let item = crate::shell::organisms::home_work::home_tasks(company, now).into_iter().find(|item| item.row.path == row.path);
        let fox = row.fox.as_deref().and_then(|id| company.profile(id));
        let agent = fox.map(|fox| self.runs_on_label(fox));
        let doing = match (&state, item.as_ref().and_then(|item| item.run)) {
            (loomfox_core::task_state::TaskState::Working { .. }, Some(run)) => Some(format!("working for {}", loomfox_core::time::age(run.turn_started(), now))),
            _ => Some(state.face(now).label.to_lowercase()),
        };
        let line = [fox.map(|fox| fox.name.clone()), agent, doing].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let id = task.id.clone().or_else(|| task.n.map(|n| format!("#{n}"))).unwrap_or_default();
        let (project, key) = (project.to_string(), task.key.clone());
        probed_wide(
            probe,
            div()
                .id(probe)
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .child(crate::shell::atoms::task_key::task_key(id, px(12.0)).text_color(theme.muted_foreground))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).child(task.title.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.5))
                                .text_color(theme.muted_foreground)
                                .children(fox.map(|fox| fox_badge(&fox.name, fox.portrait.as_ref(), 16.0)))
                                .child(div().min_w_0().truncate().child(line)),
                        ),
                )
                .child(crate::shell::molecules::task_state::state_badge(&state, format!("{probe}-state"), theme, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project, &key, window, cx))),
        )
    }

    /// The composer: your reply over a hint, Got it, no reply (E) and Send (⌘↵). `compact` is
    /// Home's row, opened in place.
    pub(in crate::shell) fn reply_composer(&self, probe: &'static str, mail: &Mail, who: &str, compact: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = mail.id.clone();
        let input = self.rp.input.as_ref().filter(|(at, _)| *at == mail.id).map(|(_, input)| input.clone());
        let Some(input) = input else { return div().into_any_element() };
        let got_id = SharedString::from(format!("{probe}-got-it"));
        let can_send = !input.read(cx).text().trim().is_empty() || !self.rp.files.is_empty();
        let weak = cx.entity().downgrade();
        let (pick, shot, change, drop_to, remove_from) = (weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak);
        let attach = crate::shell::molecules::composer::attach_menu(
            probe,
            self.rp.attach_menu,
            theme,
            move |open, _, cx| {
                let open = *open;
                let _ = change.update(cx, |this, cx| {
                    this.rp.attach_menu = open;
                    cx.notify();
                });
            },
            std::rc::Rc::new(move |_, cx| {
                let _ = pick.update(cx, |this, cx| this.reply_pick(cx));
            }),
            std::rc::Rc::new(move |_, cx| {
                let _ = shot.update(cx, |this, cx| this.reply_screenshot(cx));
            }),
            None,
            None,
        );
        let chips = crate::shell::molecules::composer::chips(
            probe,
            &self.rp.files,
            theme,
            |_| None,
            |ix| {
                let remove = remove_from.clone();
                std::rc::Rc::new(move |_, cx| {
                    let _ = remove.update(cx, |this, cx| {
                        if ix < this.rp.files.len() {
                            this.rp.files.remove(ix);
                        }
                        cx.notify();
                    });
                })
            },
        );
        let send = {
            let id = id.clone();
            crate::shell::molecules::composer::send_circle(
                // Probe ids are static: the page's and the home row's.
                if probe == "reply" { "reply-send" } else { "home-reply-send" },
                can_send,
                cx.listener(move |this, _, window, cx| {
                    this.send_reply(&id, cx);
                    this.home_sent_focus(&id, window, cx);
                }),
            )
        };
        // One bot answers a reply, so its box has the model and effort pills.
        let fox = self.current_company().and_then(|company| Self::mail_bot(company, mail).map(|fox| (company, fox)));
        let faces: Vec<AnyElement> = fox.map(|(_, fox)| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 18.0)).into_iter().collect();
        let pills: Vec<AnyElement> = fox
            .filter(|_| !compact)
            .map(|(company, fox)| {
                let mut pills = Vec::new();
                pills.extend(self.context_of(company, fox, "rp", None, theme));
                pills.extend(self.bot_pickers(fox, "rp", theme, cx));
                pills
            })
            .unwrap_or_default();
        // Home's row says what Needs you says: a question can be left to the bot ("Let Nadia
        // choose"; marking it read would leave its run waiting), anything else marked read (E).
        let got = {
            let id = id.clone();
            if compact && mail.kind == MailKind::Question {
                Button::new(got_id.clone(), format!("Let {who} choose"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.let_choose(&id, cx);
                        this.home_sent_focus(&id, window, cx);
                    }))
            } else {
                Button::new(got_id.clone(), if compact { "Mark read" } else { "Got it, no reply" })
                    .variant(ButtonVariant::Ghost)
                    .size(if compact { ButtonSize::Xs } else { ButtonSize::Md })
                    .trailing(Kbd::new("E"))
                    .on_click(cx.listener(move |this, _, _, cx| this.got_it(&id, cx)))
            }
        };
        let sends = if compact {
            format!("Sends to {who}{}", mail.task.as_deref().map(|task| format!(" in {task}")).unwrap_or_default())
        } else {
            format!("{who} reads it as mail")
        };
        let frame = crate::shell::molecules::composer::frame(theme)
                .border_color(brand::fox_orange().opacity(0.7))
                // Files dropped on the box attach as + does.
                .on_drop(move |paths: &gpui::ExternalPaths, _, cx| {
                    let paths = paths.paths().to_vec();
                    let _ = drop_to.update(cx, |this, cx| this.reply_hold(paths, cx));
                })
                .children(chips)
                .child(crate::shell::molecules::composer::text_area(format!("{probe}-text"), input));
        if compact {
            // Home's column can be ~200px wide: only + and Send sit in the box, so Send never
            // leaves it; where it goes and Mark read (Let Nadia choose) go under it, as on Needs
            // you, the button dropping to its own line when the words need the width.
            return probed_wide(
                probe,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(frame.child(crate::shell::molecules::composer::footer().child(attach).child(div().flex_1()).child(div().flex_shrink_0().child(send))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .pl(px(4.0))
                            .child(div().flex_1().min_w(px(150.0)).child(crate::shell::molecules::composer::who_line(faces, sends, theme)))
                            .child(div().flex_none().child(probed(got_id.to_string(), got))),
                    ),
            );
        }
        probed_wide(
            probe,
            frame.child(
                // In a narrow page the row wraps, so Send never leaves the box.
                crate::shell::molecules::composer::footer()
                    .flex_wrap()
                    .child(attach)
                    .child(div().min_w_0().flex().child(crate::shell::molecules::composer::who_line(faces, sends, theme)))
                    .child(div().flex_1())
                    .children(pills.into_iter().map(|pill| div().flex_shrink_0().child(pill)))
                    .child(div().flex_shrink_0().child(probed(got_id.to_string(), got)))
                    .child(div().flex_shrink_0().child(send)),
            ),
        )
    }

    /// After you replied: where the rest of the conversation is, and Next.
    fn reply_after(&self, company: &CompanyView, mail: &Mail, who: &str, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let me = NeedItem::Mail(mail.id.clone());
        let next = neighbour(&needs_order(company, &me, now), &me, true);
        let next_label = next.as_ref().map(|next| format!("Next: {}", self.need_item_title(company, next)));
        let dm = Self::mail_bot(company, mail).map(|fox| fox.id.clone());
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(div().flex_1().min_w_0().text_size(px(13.5)).text_color(theme.muted_foreground).child(format!("The rest of this conversation is in your DM with {who}.")))
            .children(dm.map(|fox| {
                probed(
                    "reply-open-dm",
                    Button::new("reply-open-dm", format!("Open DM with {who}")).variant(ButtonVariant::Outline).on_click(cx.listener(move |this, _, _, cx| this.open_direct(fox.clone(), cx))),
                )
            }))
            .children(next.zip(next_label).map(|(next, label)| {
                probed(
                    "reply-next-item",
                    crate::shell::pages::onboarding::chalk_button("reply-next-item", label, cx.listener(move |this, _, _, cx| this.go(next.page(), cx)))
                        .h(px(34.0))
                        .px(px(14.0))
                        .gap(px(8.0))
                        .text_sm()
                        .child(Kbd::new("J")),
                )
            }))
            .into_any_element()
    }

    /// What an item waiting on you is, in a few words, for Next.
    fn need_item_title(&self, company: &CompanyView, item: &NeedItem) -> String {
        match item {
            NeedItem::Approval(n) => company.home.approvals.iter().find(|each| each.n == *n).map(|each| {
                let who = self.asker_name(company, each);
                let title = heading(each);
                let short: String = title.chars().take(28).collect();
                let short = if title.chars().count() > 28 { format!("{}…", short.trim_end()) } else { short };
                format!("{who}’s {short}")
            }),
            NeedItem::Mail(id) => Self::mail_by_id(company, id).map(|mail| format!("{}’s message", mail_sender(mail))),
        }
        .unwrap_or_else(|| "the next one".into())
    }

    /// Beside the page: the bot's card, then what the message is about and when it came.
    #[allow(clippy::too_many_arguments)]
    fn reply_rail(&self, company: &CompanyView, mail: &Mail, context: &MailContext, bot: Option<&crate::data::FoxView>, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let who = bot.map(|fox| fox.name.clone()).unwrap_or_else(|| mail_sender(mail));
        let mut rows = Vec::new();
        if let Some(item) = context.approval {
            let n = item.n;
            rows.push(kv_row(
                "About",
                probed("reply-about", link_text("reply-about", format!("Approval #{n}")).on_click(cx.listener(move |this, _, _, cx| this.go(Page::Approval(n), cx)))),
                theme,
            ));
        }
        if let Some((project, row, task)) = context.task {
            let label = task.id.clone().unwrap_or_else(|| task.title.clone());
            let (project, key) = (project.to_string(), task.key.clone());
            let holder = row.fox.as_deref().and_then(|id| company.profile(id)).map(|fox| fox.name.clone());
            rows.push(kv_row(
                "Task",
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(probed("reply-task-link", link_text("reply-task-link", label).on_click(cx.listener(move |this, _, window, cx| this.open_task_page(&project, &key, window, cx)))))
                    .children(holder.map(|name| div().text_color(theme.muted_foreground).child(format!("· {name}")))),
                theme,
            ));
        }
        let channel = context.approval.and_then(|item| item.channel.clone()).map(|channel| channel.trim_start_matches('#').to_string());
        if let Some(channel) = channel {
            let label = format!("# {channel}");
            rows.push(kv_row(
                "Channel",
                probed("reply-channel", link_text("reply-channel", label).on_click(cx.listener(move |this, _, _, cx| this.open_channel(&channel, cx)))),
                theme,
            ));
        }
        if let Some(at) = loomfox_core::time::parse_rfc3339(&mail.at) {
            rows.push(kv_row("Received", format!("{} · {}", clock(at, now), loomfox_core::time::ago(at, now)), theme));
        }
        div()
            .id("reply-rail")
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
            .children(bot.map(|fox| self.bot_card(company, fox, "reply-bot", theme, cx).into_any_element()))
            .when(bot.is_some(), |this| this.child(rule(theme)))
            .child(probed_wide("reply-details", kv(rows)))
            .child(rule(theme))
            .child(div().text_size(px(12.5)).line_height(px(19.0)).text_color(theme.muted_foreground).child(format!(
                "Replies go to your DM with {who}, so the whole conversation stays in one place. {who} gets it at the end of its current turn, or is woken if it is idle."
            )))
            .into_any_element()
    }

    /// Home's Needs you row for a message, opened in place: the message, its task, a small
    /// composer with Mark read (Let Nadia choose, for a question) and Send, and Open to its
    /// page. Once you send, it stays where it was with your reply under the bot's and how it
    /// got there, until Close or Esc.
    pub(in crate::shell) fn home_reply_row(&self, ix: usize, company: &CompanyView, mail: &Mail, now: u64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let context = mail_context(company, mail);
        let bot = Self::mail_bot(company, mail);
        let who = bot.map(|fox| fox.name.clone()).unwrap_or_else(|| mail_sender(mail));
        let open = self.rp.home_open.as_deref() == Some(mail.id.as_str());
        let sent = self.rp.sent.get(&mail.id).cloned().filter(|_| open);
        let ago = loomfox_core::time::parse_rfc3339(&mail.at).map(|at| loomfox_core::time::age(at, now)).unwrap_or_default();
        let about = context.approval.map(|item| format!("to your approval: {}", full_title(item, context.task.map(|(_, _, task)| task))));
        let line = about.unwrap_or_else(|| crate::shell::templates::companies::mail_about(mail));
        let id = mail.id.clone();
        let page = Page::Reply(mail.id.clone());
        let question = mail.kind == MailKind::Question;
        // One control at the right, the same size in every state, so the row never jumps:
        // Answer (Reply for a message) folded, Open to its page while you write, Close once sent.
        let action = match (open, &sent) {
            (true, Some(_)) => {
                let id = id.clone();
                Button::new(("home-reply-close", ix), "Close").variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_home_reply(&id, window, cx);
                }))
            },
            (true, None) => Button::new(("home-reply-open", ix), "Open").variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.go(page.clone(), cx);
            })),
            (false, _) => {
                let id = id.clone();
                Button::new(("home-reply-answer", ix), if question { "Answer" } else { "Reply" }).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_home_reply(&id, window, cx);
                }))
            },
        };
        let probe = match (open, &sent) {
            (true, Some(_)) => format!("home-reply-close-{ix}"),
            (true, None) => format!("home-reply-open-{ix}"),
            (false, _) => format!("home-reply-answer-{ix}"),
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(fox_badge(&who, bot.and_then(|fox| fox.portrait.as_ref()), 28.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_size(px(13.5))
                    .child(
                        // A narrow column cuts the words, never runs them under the button.
                        div()
                            .flex()
                            .min_w_0()
                            .gap(px(4.0))
                            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(who.clone()))
                            .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(format!("{} · {ago}", match mail.kind {
                                MailKind::Question => "asks",
                                MailKind::Done => "finished",
                                MailKind::Message => "wrote",
                                MailKind::Reply => "replied",
                            }))),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(line.clone())),
            )
            .child(div().flex_none().child(probed(probe, action)));
        let mut body = div()
            .id(("home-reply", ix))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .when(open, |this| this.bg(brand::panel()))
            .when(!open, |this| this.cursor_pointer().hover(|this| this.bg(theme.accent)))
            .child(head);
        if open {
            let key = format!("home-reply-body-{}", mail.id);
            let words = self.chat_text(&key, mail.body.trim(), Some(company), theme, cx);
            let words = crate::shell::organisms::selectable_text::area(&self.ch.select, key, words, cx);
            // Return and Esc are the row's before the box hears them (a multi-line box would
            // take Return as a new line), as on the reply page; the rest bubble.
            let (capture, bubble) = (id.clone(), id.clone());
            body = body
                .when_some(self.rp.focus.as_ref().filter(|_| sent.is_some()), |this, focus| this.track_focus(focus))
                .capture_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "escape") {
                        this.home_reply_key(&capture, event, window, cx);
                    }
                }))
                .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| this.home_reply_key(&bubble, event, window, cx)))
                .child(div().min_w_0().text_size(px(14.0)).line_height(px(22.0)).child(words))
                // The task is named in the words and under the box ("Sends to Nadia in OPN-2");
                // its card is on the message's page (Open), as Home's column is too narrow for it.
                .child(match &sent {
                    Some(sent) => sent_row(sent, &who, now, theme),
                    None => self.reply_composer("home-reply", mail, &who, true, theme, cx),
                });
        } else {
            let id = id.clone();
            body = body.on_click(cx.listener(move |this, _, window, cx| this.open_home_reply(&id, window, cx)));
        }
        // Just opened: scroll Home so the box (or as much of the row as fits) shows.
        let reveal = open && self.rp.home_reveal.replace(false);
        let handle = self.rp.home_scroll.clone();
        let body = div().w_full().child(body).when(reveal, |this| {
            this.on_children_prepainted(move |bounds, window, _| {
                let (Some(row), view) = (bounds.first(), handle.bounds()) else { return };
                let below = row.bottom() + px(24.0) - view.bottom();
                // Never past the row's top: a row taller than the window shows from its head.
                let room = row.top() - px(12.0) - view.top();
                let shift = below.min(room);
                if shift > px(0.0) {
                    let offset = handle.offset();
                    handle.set_offset(gpui::point(offset.x, offset.y - shift));
                    window.refresh();
                }
            })
        });
        probed_wide(format!("home-reply-{ix}"), body)
    }

    /// Opens Home's row for message `id` in place, its composer focused and in sight.
    pub(in crate::shell) fn open_home_reply(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let who = self.current_company().and_then(|company| Self::mail_by_id(company, id)).map(mail_sender).unwrap_or_else(|| "them".into());
        let input = self.reply_input(id, &who, cx);
        self.rp.home_open = Some(id.to_string());
        self.rp.home_reveal.set(true);
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Folds Home's opened row; one you answered leaves Needs you now.
    pub(in crate::shell) fn close_home_reply(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.rp.home_open.as_deref() == Some(id) {
            self.rp.home_open = None;
        }
        window.blur(cx);
        cx.notify();
    }

    /// Once Home's opened row is sent its box is gone: its keys (Esc closes) go to the row.
    fn home_sent_focus(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.rp.home_open.as_deref() == Some(id)
            && self.rp.sent.contains_key(id)
            && let Some(focus) = self.rp.focus.clone()
        {
            window.focus(&focus, cx);
        }
    }

    /// "Let Nadia choose": the bot decides, and knows you said so (as Needs you sends it).
    pub(in crate::shell) fn let_choose(&mut self, id: &str, cx: &mut Context<Self>) {
        let who = self.current_company().and_then(|company| Self::mail_by_id(company, id)).map(mail_sender).unwrap_or_else(|| "them".into());
        let input = self.reply_input(id, &who, cx);
        input.update(cx, |input, cx| input.prefill(crate::shell::pages::needs_you::LET_CHOOSE, cx));
        self.send_reply(id, cx);
    }

    /// Home's opened row: ↵ / ⌘↵ send, E (outside the box, not for a question) is Mark read,
    /// Esc folds it.
    fn home_reply_key(&mut self, id: &str, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.rp.input.as_ref().is_some_and(|(_, input)| input.read(cx).is_composing()) {
            return;
        }
        let sent = self.rp.sent.contains_key(id);
        if !sent && self.reply_box_key(id, event, window, cx) {
            self.home_sent_focus(id, window, cx);
            cx.stop_propagation();
            return;
        }
        let keys = &event.keystroke;
        let typing = self.reply_focused(window, cx);
        let question = self.current_company().and_then(|company| Self::mail_by_id(company, id)).is_some_and(|mail| mail.kind == MailKind::Question);
        match keys.key.as_str() {
            "enter" if !sent && (keys.modifiers.platform || (typing && !keys.modifiers.shift && !keys.modifiers.alt && !keys.modifiers.control)) => {
                self.send_reply(id, cx);
                self.home_sent_focus(id, window, cx);
            },
            "escape" => self.close_home_reply(id, window, cx),
            "e" if !typing && !sent && !question && !keys.modifiers.modified() => self.got_it(id, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// Your reply under the bot's: "You 06:59", your words, and "✓ Sent · Reed was woken to read
/// it" (or that Loomfox is still reaching them).
fn sent_row(sent: &SentReply, who: &str, now: u64, theme: &Theme) -> AnyElement {
    let state = match &sent.reached {
        Some(words) => format!("Sent · {words}"),
        None => format!("Sent · reaching {who}…"),
    };
    probed_wide(
        "reply-sent",
        div()
            .flex()
            .items_start()
            .gap(px(12.0))
            .child(you_avatar(36.0, theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child("You"))
                            .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(clock(sent.at, now))),
                    )
                    .child(div().text_size(px(15.5)).line_height(px(24.0)).child(sent.text.clone()))
                    .child(probed_wide(
                        // A long "how it got there" wraps beside the check, never past the card.
                        "reply-delivery",
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.0))
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(theme.muted_foreground)
                            .child(div().flex_none().h(px(18.0)).flex().items_center().child(icon(CHECK).size(px(12.0)).text_color(theme.muted_foreground)))
                            .child(div().flex_1().min_w_0().child(state)),
                    )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::ProjectView;
    use loomfox_core::approval::Kind;

    fn approval(n: u32, title: &str, status: Status) -> Approval {
        Approval {
            n,
            stem: format!("{n}-step"),
            kind: Kind::Decision,
            title: title.into(),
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
            created: "2026-12-12T14:36:21Z".into(),
            hire: None,
            mail: None,
            workflow: None,
            browser: None,
            connector: None,
            access: None,
            simulator: None,
            plan: None,
            step: None,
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

    fn task(title: &str) -> TaskRow {
        TaskRow {
            key: "1-reproduce".into(),
            n: Some(1),
            id: Some("OPN-1".into()),
            goal: None,
            parent: None,
            deps: Vec::new(),
            blocked: None,
            title: title.into(),
            body: String::new(),
            status: loomfox_core::task::TaskStatus::Doing,
            agent: None,
            base: None,
            branch: None,
            ahead: None,
            legacy: false,
            updated: String::new(),
            pr: None,
            merges_on_github: false,
            merged: None,
            archived: false,
            labels: Vec::new(),
        }
    }

    /// The real case: approval #5's title was filed cut at 128 characters ("… a proposed fi");
    /// the task it became keeps all of it, and that is what the context line shows. Never the
    /// mail's "Re: Approval #5: Start: …" subject.
    #[test]
    fn the_context_shows_the_whole_title() {
        let cut = "Start: Reproduce the top-ranked issue from Mira's list locally and write a short note covering the root cause and a proposed fi";
        let mut five = approval(5, cut, Status::Approved);
        five.decided_at = Some("2026-12-12T21:50:32Z".into());
        let whole = task("Reproduce the top-ranked issue from Mira's list locally and write a short note covering the root cause and a proposed fix");
        let title = full_title(&five, Some(&whole));
        assert_eq!(title, whole.title);
        let (text, bold) = context_words(&five, &title, None, loomfox_core::time::parse_rfc3339("2026-12-12T22:00:00Z").unwrap());
        assert!(text.starts_with("You approved Reproduce the top-ranked issue"), "{text}");
        assert!(!text.contains("Re: Approval") && !text.contains("Start:"), "{text}");
        assert_eq!(&text[bold], whole.title);
        // With no task (or one titled otherwise), the approval's own heading.
        assert_eq!(full_title(&five, None), cut.strip_prefix("Start: ").unwrap());
        assert_eq!(full_title(&five, Some(&task("Something else"))), cut.strip_prefix("Start: ").unwrap());

        // #6: you asked for changes, with your note.
        let mut six = approval(6, "Start: Write a reusable PR-readiness checklist", Status::ChangesRequested);
        six.decision_note = Some("ok is this for local or remote on PR?".into());
        let (text, _) = context_words(&six, heading(&six), None, 0);
        assert_eq!(text, "You asked for changes on Write a reusable PR-readiness checklist: ok is this for local or remote on PR?");
    }

    fn mail(id: &str, subject: &str, body: &str, reply_to: Option<&str>) -> Mail {
        Mail {
            id: id.into(),
            from: "dispatch:9".into(),
            from_name: "Reed".into(),
            to: loomfox_core::fox::GOD.into(),
            kind: MailKind::Reply,
            subject: subject.into(),
            body: body.into(),
            reply_to: reply_to.map(str::to_string),
            task: None,
            interrupt: false,
            about: None,
            answered: false,
            at: "2026-12-12T21:58:00Z".into(),
            file: std::path::PathBuf::new(),
            verified: true,
            origin: None,
        }
    }

    /// The real case's company: approvals #5 (approved) and #6 (changes asked), task 1 in forge
    /// with Theo on it, and Reed's two replies waiting.
    fn company() -> CompanyView {
        let cut = "Start: Reproduce the top-ranked issue from Mira's list locally and write a short note covering the root cause and a proposed fi";
        let mut five = approval(5, cut, Status::Approved);
        five.decided_at = Some("2026-12-12T21:50:32Z".into());
        let mut six = approval(6, "Start: Write a reusable PR-readiness checklist", Status::ChangesRequested);
        six.decision_note = Some("ok is this for local or remote on PR?".into());
        let seven = approval(7, "Start: Triage the stale issues", Status::Pending);
        let project = ProjectView {
            id: "forge".into(),
            name: "Forge".into(),
            path: "/co/projects/forge".into(),
            repo: None,
            external: None,
            hidden: false,
            icon: None,
            detached: None,
            hooks_off: false,
            editor: None,
            land_on_main: None,
            lead: None,
        };
        let row = WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::NotGit,
            fox: Some("theo".into()),
            label: "task-1".into(),
            path: "/co/projects/forge/tasks/1".into(),
            exists: true,
            task: Some(task("Reproduce the top-ranked issue from Mira's list locally and write a short note covering the root cause and a proposed fix")),
        };
        let mut company = CompanyView { path: "/co".into(), projects: vec![project], folder_rows: vec![row], ..CompanyView::default() };
        company.home.approvals = vec![five, six, seven];
        company.home.mail = vec![
            mail("m-five", "Re: Approval #5: Start: Reproduce the top-ranked issue from Mira's list locally and write a short note covering the root cause and a proposed fi", "Done: it's task 1 in forge, assigned to Theo and started.", Some("m18f0a00ddef495d08d04")),
            mail("m-six", "Re: Approval #6: Start: Write a reusable PR-readiness checklist …template", "Both, but it lives locally.", Some("m18f0a0ab5751fa702882")),
        ];
        company
    }

    /// reply_to (by the subject the reply keeps) finds approval #5, and the task Reed named
    /// ("task 1 in forge") is the card, with its whole title on the context line.
    #[test]
    fn a_reply_finds_its_approval_and_the_task_it_names() {
        let company = company();
        let five = &company.home.mail[0];
        let context = mail_context(&company, five);
        assert_eq!(context.approval.map(|item| item.n), Some(5));
        let (project, _, task) = context.task.expect("task 1 in forge");
        assert_eq!((project, task.id.as_deref()), ("forge", Some("OPN-1")));
        let title = row_title(&company, five, "Reed").unwrap();
        assert_eq!(title, "Reed replied about: Reproduce the top-ranked issue from Mira's list locally and write a short note covering the root cause and a proposed fix");

        let six = mail_context(&company, &company.home.mail[1]);
        assert_eq!(six.approval.map(|item| item.n), Some(6));
        assert!(six.task.is_none(), "#6 named no task");
        assert_eq!(row_title(&company, &company.home.mail[1], "Reed").unwrap(), "Reed replied about: Write a reusable PR-readiness checklist");
    }

    /// ‹ › and J / K: the waiting approval, then the two messages; a message answering a
    /// question you asked is kept with its approval, not listed on its own.
    #[test]
    fn next_goes_through_approvals_then_messages() {
        let mut company = company();
        let now = loomfox_core::time::parse_rfc3339("2026-12-12T22:10:00Z").unwrap();
        let me = NeedItem::Mail("m-five".into());
        let order = needs_order(&company, &me, now);
        assert_eq!(order, vec![NeedItem::Approval(7), NeedItem::Mail("m-five".into()), NeedItem::Mail("m-six".into())]);
        assert_eq!(neighbour(&order, &me, true), Some(NeedItem::Mail("m-six".into())));

        // You asked on #7 and Reed answered with a plain reply to the question's mail.
        company.home.approvals[2].questions.push(loomfox_core::approval::Question {
            by: loomfox_core::fox::GOD.into(),
            text: "Which repo?".into(),
            at: "2026-12-12T22:00:00Z".into(),
            mail: Some("m-question".into()),
            answer: None,
            answered_at: None,
        });
        company.home.mail.push(mail("m-answer", "Re: Approval #7: Start: Triage the stale issues", "forge", Some("m-question")));
        assert!(answers_question(&company, &company.home.mail[2]));
        assert!(!needs_order(&company, &me, now).contains(&NeedItem::Mail("m-answer".into())));
    }

    /// How a reply reached the bot, in the words under it.
    #[test]
    fn delivery_words() {
        use crate::host::decided::Reached;
        assert_eq!(reached_words("Reed", &Reached::Woken(12)), "Reed was woken to read it");
        assert_eq!(reached_words("Reed", &Reached::AtTurnEnd), "Reed gets it when its turn ends");
        assert_eq!(reached_words("Reed", &Reached::AfterDraft), "Reed gets it once you send or clear what you typed in its session");
        assert_eq!(reached_words("Reed", &Reached::Typed), "Reed is reading it now");
        assert_eq!(reached_words("Reed", &Reached::Asks), "Reed is asking you something, and reads this after your answer");
    }

    /// Home's Needs you row answered in place, on the real Shell.
    mod home_row {
        use super::super::*;
        use gpui::{EntityInputHandler, Modifiers, TestAppContext, VisualTestContext};
        use std::path::{Path, PathBuf};

        const QUESTION: &str = "mhomeq0000001";
        const MESSAGE: &str = "mhomem0000001";

        /// A Loomfox folder with one company, its bots Nadia and Reed, Nadia's question and
        /// Reed's message waiting on you: (dir, root, company).
        fn home_root() -> (tempfile::TempDir, PathBuf, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("loomfox");
            let company = root.join("globes/demo/companies/opn");
            std::fs::create_dir_all(company.join("mail/god/new")).unwrap();
            std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
            for (id, name) in [("nadia", "Nadia"), ("reed", "Reed")] {
                std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
                std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
            }
            let mail = |file: &str, id: &str, from: &str, name: &str, kind: &str, at: &str, body: &str| {
                std::fs::write(
                    company.join(format!("mail/god/new/{file}.toml")),
                    format!("id = \"{id}\"\nfrom = \"worker:{from}\"\nfrom_name = \"{name}\"\nto = \"GOD\"\ntype = \"{kind}\"\nsubject = \"About the brief\"\nbody = \"{body}\"\ninterrupt = false\nat = \"{at}\"\n"),
                )
                .unwrap();
            };
            mail("1797260000-q", QUESTION, "nadia", "Nadia", "question", "2026-12-15T05:40:00Z", "New visitors or regulars first?");
            mail("1797260100-m", MESSAGE, "reed", "Reed", "message", "2026-12-15T05:45:00Z", "I would store one row per reaction.");
            (dir, root, company)
        }

        /// The app on `root`'s company Home, with message `id`'s row opened in place.
        fn open_row<'a>(cx: &'a mut TestAppContext, root: &Path, id: &str) -> (gpui::Entity<Shell>, &'a mut VisualTestContext) {
            cx.update(crate::tokens::theme::init);
            let root = root.to_path_buf();
            let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
            let id = id.to_string();
            shell.update_in(cx, |shell, window, cx| {
                shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
                shell.go(Page::Home, cx);
                shell.open_home_reply(&id, window, cx);
            });
            cx.run_until_parked();
            (shell, cx)
        }

        fn type_in(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext, text: &str) {
            let input = shell.read_with(cx, |shell, _| shell.rp.input.as_ref().map(|(_, input)| input.clone())).expect("the row has a box");
            input.update(cx, |input, cx| input.prefill(text, cx));
            cx.run_until_parked();
        }

        fn shown(cx: &mut VisualTestContext, name: &'static str) -> bool {
            cx.run_until_parked();
            cx.debug_bounds(name).is_some()
        }

        fn waiting(company: &Path, file: &str) -> bool {
            company.join(format!("mail/god/new/{file}.toml")).exists()
        }

        /// The bug: on Home, Return put a new line in the box and sent nothing (the box heard it
        /// first). Return sends, as on the reply page, and the row stays where it was with your
        /// reply under the question until Esc folds it.
        #[gpui::test]
        fn return_sends_from_home_and_the_row_keeps_your_reply_until_esc(cx: &mut TestAppContext) {
            let (_dir, root, company) = home_root();
            let (shell, cx) = open_row(cx, &root, QUESTION);
            assert!(shown(cx, "home-reply-send") && shown(cx, "home-reply-open-0"), "the row is open with its box");
            type_in(&shell, cx, "New visitors first.");
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            let sent = shell.read_with(cx, |shell, _| shell.rp.sent.get(QUESTION).map(|sent| sent.text.clone()));
            assert_eq!(sent.as_deref(), Some("New visitors first."), "Return sent the reply");
            assert!(!waiting(&company, "1797260000-q"), "the question left Needs you");
            assert!(shown(cx, "reply-delivery") && shown(cx, "home-reply-close-0"), "the row stays, with Sent and Close");
            assert!(shell.read_with(cx, |shell, _| shell.rp.home_open.as_deref() == Some(QUESTION)));

            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.rp.home_open.clone()), None, "Esc closes the answered row");
        }

        /// While the bot works, its message can still be answered, with Return (above) and with
        /// Send.
        #[gpui::test]
        fn send_replies_while_the_bot_works(cx: &mut TestAppContext) {
            let (_dir, root, company) = home_root();
            let (shell, cx) = open_row(cx, &root, MESSAGE);
            shell.update(cx, |shell, _| {
                shell.direct.busy = Some("Reed is writing…".into());
                shell.direct.busy_since = Some(loomfox_core::time::now_secs() - 38);
            });
            type_in(&shell, cx, "One row per reaction.");
            let send = cx.debug_bounds("home-reply-send").expect("Send");
            cx.simulate_click(send.center(), Modifiers::default());
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.rp.sent.get(MESSAGE).map(|sent| sent.text.clone())).as_deref(), Some("One row per reaction."));
            assert!(!waiting(&company, "1797260100-m"), "written, and it left Needs you");
        }

        /// Send shows your reply under the message, and empties the box, before anything is
        /// written; the reply is written (and the message leaves Needs you) off the UI thread.
        #[gpui::test]
        fn your_reply_shows_before_it_is_written(cx: &mut TestAppContext) {
            let (_dir, root, company) = home_root();
            let (shell, cx) = open_row(cx, &root, MESSAGE);
            type_in(&shell, cx, "One row per reaction is fine.");
            shell.update(cx, |shell, cx| shell.send_reply(MESSAGE, cx));
            let sent = shell.read_with(cx, |shell, _| shell.rp.sent.get(MESSAGE).map(|sent| sent.text.clone()));
            assert_eq!(sent.as_deref(), Some("One row per reaction is fine."), "shown at once");
            let input = shell.read_with(cx, |shell, _| shell.rp.input.as_ref().map(|(_, input)| input.clone())).unwrap();
            assert_eq!(input.read_with(cx, |input, _| input.text().to_string()), "");
            assert!(waiting(&company, "1797260100-m"), "not written yet");
            cx.run_until_parked();
            assert!(!waiting(&company, "1797260100-m"), "written");
            assert!(shell.read_with(cx, |shell, _| shell.rp.sent.contains_key(MESSAGE)));
        }

        /// ⇧↵ is a new line, and Return while an IME composes (Korean) belongs to the IME: neither
        /// sends.
        #[gpui::test]
        fn shift_return_and_a_composing_ime_never_send(cx: &mut TestAppContext) {
            let (_dir, root, company) = home_root();
            let (shell, cx) = open_row(cx, &root, QUESTION);
            type_in(&shell, cx, "New visitors");
            cx.simulate_keystrokes("shift-enter");
            cx.run_until_parked();
            let input = shell.read_with(cx, |shell, _| shell.rp.input.as_ref().map(|(_, input)| input.clone())).unwrap();
            assert!(input.read_with(cx, |input, _| input.text().contains('\n')), "⇧↵ breaks the line");
            assert!(shell.read_with(cx, |shell, _| shell.rp.sent.is_empty()), "⇧↵ sends nothing");

            input.update_in(cx, |input, window, cx| input.replace_and_mark_text_in_range(None, "한", None, window, cx));
            assert!(input.read_with(cx, |input, _| input.is_composing()));
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert!(shell.read_with(cx, |shell, _| shell.rp.sent.is_empty()), "Return while composing sends nothing");
            assert!(waiting(&company, "1797260000-q"));
        }

        /// A question's row offers "Let Nadia choose" (Needs you's words), which sends the bot
        /// its own call; it never marks the question read and leaves Nadia's run waiting.
        #[gpui::test]
        fn a_question_lets_the_bot_choose_instead_of_marking_it_read(cx: &mut TestAppContext) {
            let (_dir, root, company) = home_root();
            let (shell, cx) = open_row(cx, &root, QUESTION);
            let bounds = cx.debug_bounds("home-reply-got-it").expect("the second action is drawn");
            cx.simulate_click(bounds.center(), Modifiers::default());
            cx.run_until_parked();
            let sent = shell.read_with(cx, |shell, _| shell.rp.sent.get(QUESTION).map(|sent| sent.text.clone()));
            assert_eq!(sent.as_deref(), Some(crate::shell::pages::needs_you::LET_CHOOSE));
            assert!(!waiting(&company, "1797260000-q"));
            assert!(shown(cx, "home-reply-close-0"), "and the row stays with what was sent");
        }

        /// A message's row offers Mark read, which marks it read and folds the row.
        #[gpui::test]
        fn a_message_is_marked_read_from_its_row(cx: &mut TestAppContext) {
            let (_dir, root, company) = home_root();
            let (shell, cx) = open_row(cx, &root, MESSAGE);
            let bounds = cx.debug_bounds("home-reply-got-it").expect("Mark read is drawn");
            cx.simulate_click(bounds.center(), Modifiers::default());
            cx.run_until_parked();
            assert!(!waiting(&company, "1797260100-m"), "read");
            assert!(shell.read_with(cx, |shell, _| shell.rp.sent.is_empty() && shell.rp.home_open.is_none()), "nothing sent; the row folds");
        }
    }
}
