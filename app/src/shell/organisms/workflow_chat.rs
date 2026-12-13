//! Drafting a workflow by talking to the company's lead (Direct › the lead, or Draft a workflow
//! under a post that @-mentions it): the conversation, its quick replies, "<name> is drafting…"
//! or why it couldn't answer, and the draft panel beside it ("not saved yet · updates as you
//! talk", the steps a reply changed marked "just changed", Open in editor, Dry run, Create).
//! The conversation and draft live in [`loomfox_core::workflow_chat`].

use std::rc::Rc;

use gpui::{AnyElement, Context, Entity, Focusable, FontWeight, Window, div, prelude::*, px};
use loomfox_core::workflow::{self, Workflow};
use loomfox_core::workflow_chat::{self, Turn};

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::chat_scroll::ChatScroll;
use crate::shell::molecules::foxes::LinkLook;
use crate::shell::organisms::prompt_input::{PromptActions, PromptInput, prompt_input};
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::workflows::{panel, who_label};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::scroll_area::ScrollArea;

/// The conversation with the lead, as shown.
pub(in crate::shell) struct DirectUi {
    /// Whose conversation is loaded (a worker id).
    pub fox: String,
    pub turns: Vec<Turn>,
    /// Everything the bot sent you, read or not, oldest first: shown among the turns at the
    /// time each came ([`crate::shell::organisms::dm_mail`]).
    pub mails: Vec<loomfox_core::mail::Mail>,
    /// The message the box answers (a task's): sent as Needs you sends a reply, not as a DM turn.
    pub reply_to: Option<String>,
    /// How your last reply to a message reached the bot, in words.
    pub reached: Option<String>,
    /// Your `rated` and `retried` lines about this conversation's answers, oldest first.
    pub events: Vec<loomfox_core::activity::Event>,
    pub draft: Option<Workflow>,
    /// The steps the last reply changed.
    pub changed: Vec<usize>,
    /// The last reply changed the budget per run.
    pub budget_changed: bool,
    /// "Reed is drafting…" while a reply is on its way.
    pub busy: Option<String>,
    /// When the reply on its way was asked for (Unix seconds): its live line says how long.
    pub busy_since: Option<u64>,
    /// Why the last reply couldn't be read; Try again asks again.
    pub error: Option<String>,
    /// Bumped per call: a reply to an older one is dropped.
    pub run: u64,
    pub input: PromptInput,
    /// Create's outcome: the workflow it saved, or why not.
    pub created: Option<Result<String, String>>,
    /// The channel whose page shows the conversation at the side.
    pub side: Option<String>,
    /// The panel shows the dry run's card.
    pub dry: bool,
    /// Direct shows every worker's row, not only the first few.
    pub more: bool,
    /// The draft's step being renamed in place, and its box.
    pub editing: Option<usize>,
    pub step_input: Entity<TextInput>,
    /// The box under the steps that adds one.
    pub add_input: Entity<TextInput>,
    /// The step whose "who" menu is open.
    pub who_menu: Option<usize>,
    /// Why the last change by hand didn't take.
    pub step_error: Option<String>,
    /// The model or effort pill whose menu is open: the box it is in (`dm`, `tp`, `rp`) and which.
    pub menu: Option<(&'static str, crate::shell::organisms::dm_model::Menu)>,
    /// The + menu of the box is open.
    pub attach_menu: bool,
    /// The conversation's scroll: it follows the answers down while you are at the bottom.
    pub scroll: ChatScroll,
}

impl DirectUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let input = PromptInput::new("What should happen, and when?", cx);
        cx.subscribe(&input.text, |_, _, _: &crate::ui::input::InputEvent, cx| cx.notify()).detach();
        let step_input = cx.new(TextInput::new);
        cx.subscribe(&step_input, |this: &mut Shell, _, event: &InputEvent, cx| {
            if let (InputEvent::Submit(text), Some(ix)) = (event, this.direct.editing) {
                this.direct_step_edit(workflow_chat::StepEdit::Rename(ix, text.to_string()), cx);
            }
        })
        .detach();
        let add_input = cx.new(|cx| TextInput::new(cx).placeholder("Add a step"));
        cx.subscribe(&add_input, |this: &mut Shell, input, event: &InputEvent, cx| {
            if let InputEvent::Submit(text) = event {
                let text = text.to_string();
                this.direct_step_edit(workflow_chat::StepEdit::Add(text), cx);
                if this.direct.step_error.is_none() {
                    input.update(cx, |input, cx| input.prefill("", cx));
                }
            }
        })
        .detach();
        Self {
            fox: String::new(),
            turns: Vec::new(),
            mails: Vec::new(),
            reply_to: None,
            reached: None,
            events: Vec::new(),
            draft: None,
            changed: Vec::new(),
            budget_changed: false,
            busy: None,
            busy_since: None,
            error: None,
            run: 0,
            input,
            created: None,
            side: None,
            dry: false,
            more: false,
            editing: None,
            step_input,
            add_input,
            who_menu: None,
            step_error: None,
            menu: None,
            attach_menu: false,
            scroll: ChatScroll::default(),
        }
    }
}

/// The company's lead: your top bot, a CEO first (`channel::pick_lead`, as channels use).
pub(in crate::shell) fn lead_of(company: &CompanyView) -> Option<&FoxView> {
    company.lead(None)
}

/// A role as people read it: the usual short titles ("ceo") in capitals, others as written.
pub(in crate::shell) fn role_label(role: &str) -> String {
    const SHORT: [&str; 7] = ["ceo", "cto", "cfo", "coo", "cmo", "cpo", "vp"];
    if SHORT.contains(&role.to_lowercase().as_str()) { role.to_uppercase() } else { role.to_string() }
}

/// Whether `post` asks the lead for something that reads like a workflow: it @-mentions the lead
/// and has a word like "every" or "workflow".
pub(in crate::shell) fn asks_for_a_workflow(company: &CompanyView, post: &loomfox_core::channel::Post) -> bool {
    let Some(lead) = lead_of(company) else { return false };
    post.by == loomfox_core::fox::GOD && post.mentions.contains(&lead.id) && workflow_chat::reads_like_a_workflow(&post.text)
}

impl Shell {
    /// Loads the conversation with `fox` (when it isn't the one shown).
    fn direct_load(&mut self, fox: &str) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        if self.direct.fox != fox {
            self.direct.run += 1;
            self.direct.busy = None;
            self.direct.error = None;
            self.direct.changed.clear();
            self.direct.budget_changed = false;
            self.direct.created = None;
            self.direct.dry = false;
            self.direct.reached = None;
        }
        self.direct.turns = workflow_chat::turns(&path, fox);
        self.direct_mail_load(&path, fox);
        self.direct.events = crate::shell::organisms::ai::dm::dm_events(&path, fox);
        self.direct.draft = workflow_chat::draft(&path, fox);
        self.direct.fox = fox.to_string();
    }

    /// Whether the conversation shown is with the lead (who drafts a workflow), not another worker.
    pub(in crate::shell) fn direct_is_lead(&self) -> bool {
        self.current_company().and_then(lead_of).is_some_and(|lead| lead.id == self.direct.fox)
    }

    /// Direct › a worker: its page. The lead's drafts a workflow; anyone else's is a conversation.
    pub(in crate::shell) fn open_direct(&mut self, fox: String, cx: &mut Context<Self>) {
        self.go(crate::shell::templates::companies::Page::Direct(fox), cx);
    }

    /// Loads Direct › `fox` for its page, from every way there (its row, a bot's Message, the
    /// org chart): the conversation and the bot's mail, and the box's hint.
    pub(in crate::shell) fn direct_prepare(&mut self, fox: &str, cx: &mut Context<Self>) {
        self.direct_load(fox);
        self.direct_pick_reply();
        let hint = if self.direct_is_lead() {
            match (&self.direct.draft, self.current_company().and_then(|company| company.profile(fox))) {
                (Some(_), Some(lead)) => format!("Tell {} what to change, or edit the steps on the right", lead.name),
                _ => "What should happen, and when?".to_string(),
            }
        } else {
            let name = self.current_company().and_then(|company| company.profile(fox)).map(|fox| fox.name.clone()).unwrap_or_default();
            format!("Message {name}")
        };
        self.direct.input.text.update(cx, |input, cx| input.set_placeholder(hint, cx));
        self.direct.side = None;
        self.ch.notice = None;
        self.load_skills();
    }

    /// Draft a workflow under a channel post: the conversation opens at the side of the channel,
    /// with the post (without the @-mention) as your message.
    pub(in crate::shell) fn draft_from_post(&mut self, channel: String, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lead) = self.current_company().and_then(lead_of).map(|fox| (fox.id.clone(), fox.name.clone())) else { return };
        self.direct_load(&lead.0);
        self.ch.thread = None;
        self.direct.side = Some(channel);
        let text = strip_mention(&text, &lead.0, &lead.1);
        self.direct_say(text, &[], window, cx);
    }

    /// Send: your message, then the lead is asked.
    pub(in crate::shell) fn direct_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.direct.input.text.read(cx).text().to_string();
        let held = self.direct.input.files.clone();
        if text.trim().is_empty() && held.is_empty() {
            return;
        }
        // `/name …` runs a skill of yours in your notes, as from a channel; it never reaches the bot.
        self.ch.notice = None;
        let input = self.direct.input.text.clone();
        if held.is_empty() && self.send_slash_from(&text, input, cx) {
            return;
        }
        // Answering a task's message: it goes to the task's run, as Needs you sends it.
        let reply = self.direct.side.is_none().then(|| self.direct_reply_target().map(|mail| mail.id.clone())).flatten();
        let sent = match reply {
            Some(id) => self.direct_send_reply(&id, text, &held, cx),
            None => self.direct_say(text, &held, window, cx),
        };
        if sent {
            self.direct.input.text.update(cx, |input, cx| input.set_text("", window, cx));
            self.direct.input.files.clear();
        }
    }

    /// Writes `text` down as your message, with `held` files saved in the conversation's folder
    /// (the bot's prompt names them), and asks the lead; false when it wasn't sent.
    pub(in crate::shell) fn direct_say(&mut self, text: String, held: &[std::path::PathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.direct.busy.is_some() {
            return false;
        }
        let Some(company) = self.current_company() else { return false };
        let folder = workflow_chat::files_dir(&company.path, &self.direct.fox);
        let saved = crate::shell::molecules::attachments::attach_into(&folder, held).map(|names| names.into_iter().map(|name| folder.join(name)).collect::<Vec<_>>());
        let said = saved.and_then(|saved| workflow_chat::say(&company.path, &self.direct.fox, &text, &saved));
        match said {
            Ok(turn) => {
                self.direct.turns.push(turn);
                self.direct.scroll.yours();
                self.direct_ask(window, cx);
                true
            },
            Err(error) => {
                self.direct.error = Some(error);
                cx.notify();
                false
            },
        }
    }

    /// Holds files in the DM's box, each once.
    fn direct_hold(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        crate::shell::molecules::attachments::add_unique(&mut self.direct.input.files, paths);
        cx.notify();
    }

    /// + in the DM's box: pick files to send with the message.
    fn direct_pick(&mut self, cx: &mut Context<Self>) {
        self.direct.attach_menu = false;
        #[cfg(feature = "screenshot")]
        if let Some(paths) = std::env::var_os("LOOMFOX_PICK_FILES") {
            self.direct_hold(std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty()).collect(), cx);
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |this, cx| this.direct_hold(paths, cx));
        })
        .detach();
    }

    /// Screenshot in the + menu: the system's selection tool, the picture held in the box.
    fn direct_screenshot(&mut self, cx: &mut Context<Self>) {
        self.direct.attach_menu = false;
        let job = cx.background_executor().spawn(async { crate::shell::molecules::attachments::capture_screen() });
        cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| match found {
                Ok(Some(path)) => this.direct_hold(vec![path], cx),
                Ok(None) => {},
                Err(error) => {
                    this.direct.error = Some(error);
                    cx.notify();
                },
            });
        })
        .detach();
    }

    /// Asks the lead about the conversation as it stands (Send, a quick reply, Try again).
    pub(in crate::shell) fn direct_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.direct.busy.is_some() {
            return;
        }
        if !self.direct_is_lead() {
            return self.direct_ask_worker(window, cx);
        }
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let fox = self.direct.fox.clone();
        let mut refused = None;
        let started = company
            .profile(&fox)
            .ok_or_else(|| "they aren't in this company any more".to_string())
            .and_then(|lead| self.writer_for(&path, lead))
            .map(|writer| self.dm_chosen(writer))
            .and_then(|writer| {
                let offer = self.wf_offer();
                let (turns, reading, line) = Self::dm_files(&path, &fox, &self.direct.turns, &writer.who);
                refused = line;
                let prompt = workflow_chat::prompt(&offer, &writer.who, &turns, self.direct.draft.as_ref());
                Self::ask_as_reading(writer, prompt, reading, cx).map(|(who, task)| (who, task, offer))
            });
        let (who, task, offer) = match started {
            Ok(started) => started,
            Err(error) => {
                self.direct.error = Some(error);
                cx.notify();
                return;
            },
        };
        self.direct.run += 1;
        let run = self.direct.run;
        self.direct.busy = Some(format!("{who} is drafting…"));
        crate::platform::play_sent_sound();
        self.direct.busy_since = Some(loomfox_core::time::now_secs());
        self.tick_while_live(cx);
        self.direct.error = refused;
        self.direct.created = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.direct.run != run || this.direct.fox != fox {
                    return;
                }
                this.direct.busy = None;
                let before = this.direct.draft.clone();
                let read = reply
                    .map_err(|error| error.lines().next().unwrap_or_default().chars().take(160).collect::<String>())
                    .and_then(|reply| workflow_chat::parse_reply(&reply, &offer))
                    .and_then(|reply| workflow_chat::answer(&path, &fox, &reply));
                match read {
                    Ok(turn) => {
                        this.direct.turns.push(turn);
                        this.direct.draft = workflow_chat::draft(&path, &fox);
                        if let Some(after) = &this.direct.draft
                            && before.as_ref() != Some(after)
                        {
                            this.direct.changed = workflow_chat::changed_steps(before.as_ref(), after);
                            this.direct.budget_changed = workflow_chat::budget_changed(before.as_ref(), after);
                            this.direct.dry = false;
                        }
                    },
                    Err(why) => this.direct.error = Some(format!("{who} couldn't answer that: {}.", why.trim().trim_end_matches('.'))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What a DM call with attachments is made from: the turns with their files' paths pointing
    /// at private copies, the guard of the folder holding them (the call may read there and
    /// nowhere else; it is removed when the guard drops), and the line to show when a file
    /// couldn't be copied. The shared `files/` folder is never granted: it may hold links
    /// ([`loomfox_core::dm_read`]). Without files the call has no tools.
    fn dm_files(company: &std::path::Path, fox: &str, turns: &[Turn], who: &str) -> (Vec<Turn>, Option<loomfox_core::dm_read::DmRead>, Option<String>) {
        let state = crate::ui_state::state_dir().unwrap_or_else(std::env::temp_dir);
        match loomfox_core::dm_read::prepare(&state, company, fox, turns) {
            Ok(None) => (turns.to_vec(), None, None),
            Ok(Some(prepared)) => {
                let line = prepared.skipped_line(who);
                (prepared.turns, prepared.read, line)
            },
            Err(_) => (turns.to_vec(), None, Some(format!("{who} can't open these files: their folder isn't safe to share (it's a link or has unusual characters)."))),
        }
    }

    /// A worker's answer (not the lead's): one call with its soul and instructions, with no
    /// tools unless the chat has files (then Read, in their folder only),
    /// read as plain text.
    fn direct_ask_worker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let (path, name) = (company.path.clone(), company.name.clone());
        let fox = self.direct.fox.clone();
        let mut refused = None;
        let started = company
            .profile(&fox)
            .ok_or_else(|| "they aren't in this company any more".to_string())
            .and_then(|worker| self.writer_for(&path, worker))
            .map(|writer| self.dm_chosen(writer))
            .and_then(|writer| {
                let (turns, reading, line) = Self::dm_files(&path, &fox, &self.direct.turns, &writer.who);
                refused = line;
                let prompt = workflow_chat::chat_prompt(&name, &writer.who, &turns);
                Self::ask_as_reading(writer, prompt, reading, cx)
            });
        let (who, task) = match started {
            Ok(started) => started,
            Err(error) => {
                self.direct.error = Some(error);
                cx.notify();
                return;
            },
        };
        self.direct.run += 1;
        let run = self.direct.run;
        self.direct.busy = Some(format!("{who} is writing…"));
        crate::platform::play_sent_sound();
        self.direct.busy_since = Some(loomfox_core::time::now_secs());
        self.tick_while_live(cx);
        self.direct.error = refused;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.direct.run != run || this.direct.fox != fox {
                    return;
                }
                this.direct.busy = None;
                let read = reply
                    .map_err(|error| error.lines().next().unwrap_or_default().chars().take(160).collect::<String>())
                    .and_then(|reply| workflow_chat::answer_text(&path, &fox, &reply));
                match read {
                    Ok(turn) => this.direct.turns.push(turn),
                    Err(why) => this.direct.error = Some(format!("{who} couldn't answer that: {}.", why.trim().trim_end_matches('.'))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open in editor: the draft on the New workflow page.
    fn direct_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.direct.draft.clone() {
            self.edit_workflow(draft, window, cx);
        }
    }

    /// Dry run: the draft to the lead, as on the New workflow page, its card in the panel.
    fn direct_dry_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.direct.draft.clone() else { return };
        self.wf.draft = draft;
        self.direct.dry = true;
        self.wf_dry_run(window, cx);
    }

    /// Create (Save, once created): the draft as a workflow. Its id goes back into the draft, so
    /// Create again saves the same workflow.
    fn direct_create(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.direct.draft.clone() else { return };
        let Some(view) = self.current_company() else { return };
        let path = view.path.clone();
        let Some(company) = loomfox_core::Company::open(&path) else { return };
        let saved = if draft.id.is_empty() { workflow::create(&company, &draft) } else { workflow::save(&company, &draft) };
        crate::shell::atoms::changes::mark("dm-created");
        self.direct.created = Some(match saved {
            Ok(saved) => {
                let _ = workflow_chat::save_draft(&path, &self.direct.fox, &saved);
                self.direct.draft = Some(saved.clone());
                if let Some(view) = self.companies.get_mut(self.company) {
                    view.workflows.retain(|other| other.id != saved.id);
                    view.workflows.push(saved.clone());
                    view.workflows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
                }
                Ok(saved.id)
            },
            Err(error) => Err(error),
        });
        cx.notify();
    }

    /// Open (after Create): the saved workflow in the editor.
    fn direct_open_saved(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.current_company().and_then(|company| company.workflows.iter().find(|item| item.id == id).cloned());
        if let Some(saved) = saved {
            self.edit_workflow(saved, window, cx);
        }
    }

    /// For the click checks: `{fox|turns|draft steps|changed|busy|error|created}`.
    #[cfg(feature = "screenshot")]
    pub(in crate::shell) fn dm_state(&self) -> String {
        let dm = &self.direct;
        format!(
            "{}|turns:{}|draft:{}|changed:{}{}|busy:{}|err:{}|created:{}|side:{}",
            dm.fox,
            dm.turns.len(),
            dm.draft.as_ref().map(|draft| draft.steps.len().to_string()).unwrap_or_else(|| "none".into()),
            dm.changed.iter().map(usize::to_string).collect::<Vec<_>>().join("+"),
            if dm.budget_changed { "+budget" } else { "" },
            dm.busy.is_some(),
            dm.error.is_some(),
            match &dm.created {
                None => "no".to_string(),
                Some(Ok(id)) => id.clone(),
                Some(Err(_)) => "failed".into(),
            },
            dm.side.as_deref().unwrap_or("none"),
        )
    }

    /// The conversation: the messages, quick replies under the lead's last one, what is going on,
    /// and the box to write in. `narrow` is the side panel on a channel page.
    pub(in crate::shell) fn direct_chat(&self, lead: &FoxView, narrow: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::shell::organisms::dm_mail::{DmRow, dm_rows};
        let dm = &self.direct;
        let last = dm.turns.len().saturating_sub(1);
        let company = self.current_company();
        let at = |ts: &str| loomfox_core::time::parse_rfc3339(ts).unwrap_or(0);
        // Each row and when it came: the turns, and the bot's mail to you among them.
        let mut rows: Vec<(u64, AnyElement)> = Vec::new();
        for row in dm_rows(&dm.turns, &dm.mails, &lead.id) {
            let ix = match row {
                DmRow::Mail(n) => {
                    if let Some(company) = company {
                        rows.push((at(&dm.mails[n].at), self.dm_mail_row(company, lead, n, theme, cx)));
                    }
                    continue;
                },
                DmRow::Turn(ix) => ix,
            };
            let turn = &dm.turns[ix];
            let mut extra: Vec<AnyElement> = Vec::new();
            if turn.drafted {
                extra.push(div().text_xs().text_color(brand::apricot()).child("updated the draft").into_any_element());
            }
            if !turn.yours() && ix == last && dm.busy.is_none() && !turn.questions.is_empty() {
                extra.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(turn.questions.iter().enumerate().map(|(n, question)| {
                            let text = question.clone();
                            probed(
                                format!("dm-q-{n}"),
                                Button::new(("dm-q", n), question.clone()).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.direct_say(text.clone(), &[], window, cx);
                                    },
                                )),
                            )
                        }))
                        .into_any_element(),
                );
            }
            rows.push((at(&turn.ts), self.dm_turn(lead, ix, extra, theme, cx)));
        }
        // Loomfox's budget warning, among the rows at the time the bot passed its alert.
        if let Some(card) = self.budget_post(lead, theme, cx) {
            let alert = lead.budget_alert.unwrap_or(0);
            let ix = rows.iter().position(|(when, _)| *when > alert).unwrap_or(rows.len());
            rows.insert(ix, (alert, card));
        }
        let rows: Vec<AnyElement> = rows.into_iter().map(|(_, row)| row).collect();
        let body: Vec<AnyElement> = if rows.is_empty() {
            let hint = if self.direct_is_lead() {
                format!(
                    "Tell {} what should happen, and when. It asks what it needs and keeps a draft of the workflow beside the conversation.",
                    lead.name
                )
            } else {
                format!("Ask {} anything about their work. Each message gets one answer, it can read files you attach and nothing else: nothing runs here.", lead.name)
            };
            vec![div().text_sm().text_color(theme.muted_foreground).child(hint).into_any_element()]
        } else {
            rows
        };
        let status = match (&dm.busy, &dm.error) {
            // The answer on its way: who, and how long it has thought (the lead drafts).
            (Some(_), _) => {
                let secs = loomfox_core::time::now_secs().saturating_sub(dm.busy_since.unwrap_or_else(loomfox_core::time::now_secs));
                let verb = if self.direct_is_lead() { "Drafting" } else { "Thinking" };
                let face = self.bot_link("dm-busy-face", &lead.id, LinkLook::Face, crate::shell::molecules::foxes::fox_avatar(&lead.name, lead.portrait.as_ref(), 24.0), cx);
                let name = self.bot_link("dm-busy-name", &lead.id, LinkLook::Name, lead.name.clone(), cx);
                let line = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(crate::shell::molecules::chat::dots("dm-busy", theme, cx))
                    .child(format!("{verb} · {}", crate::shell::molecules::chat::short_elapsed(secs)));
                Some(probed("dm-busy", crate::shell::molecules::chat::bot_row(face, name, line, theme).px_0()))
            },
            (None, Some(error)) => Some(probed(
                "dm-error",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_sm().text_color(theme.destructive).child(error.clone()))
                    // A reply to a message that didn't go is sent again with Send, not asked again.
                    .when(dm.reply_to.is_none(), |this| {
                        this.child(probed(
                            "dm-retry",
                            Button::new("dm-retry", "Try again")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(|this, _, window, cx| this.direct_ask(window, cx))),
                        ))
                    }),
            )),
            // How your reply to a task's message reached the bot.
            (None, None) if dm.reached.is_some() && !narrow => {
                dm.reached.clone().map(|words| probed("dm-reached", div().text_xs().text_color(theme.muted_foreground).child(words)))
            },
            // Why a `/name` wasn't run (beside a channel, its page shows this).
            _ if !narrow => self.ch.notice.clone().map(|notice| probed("dm-notice", div().text_sm().text_color(brand::fox_orange()).child(notice))),
            _ => None,
        };
        // A turn already on its way keeps the model it started with: a change waits.
        let waits = (dm.busy.is_some() && self.dm_pick() != Default::default())
            .then(|| probed("dm-model-hint", div().text_xs().text_color(theme.muted_foreground).child(format!("Applies from {}’s next turn", lead.name))));
        let typed = dm.input.text.read(cx).text().to_string();
        let skills = company.and_then(|company| self.skills_picker(company, &dm.input.text, &typed, if narrow { "dm-side" } else { "dm" }, theme, cx));
        let send = cx.entity().downgrade();
        let weak = cx.entity().downgrade();
        let (pick, remove, add, shot, change) = (weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak);
        let actions = PromptActions {
            attach: Some(Rc::new(move |_, cx| {
                let _ = pick.update(cx, |this, cx| this.direct_pick(cx));
            })),
            remove: Rc::new(move |ix, _, cx| {
                let _ = remove.update(cx, |this, cx| {
                    if ix < this.direct.input.files.len() {
                        this.direct.input.files.remove(ix);
                    }
                    cx.notify();
                });
            }),
            send: Rc::new(move |window, cx| {
                let _ = send.update(cx, |this, cx| this.direct_send(window, cx));
            }),
            pickers: self.bot_pickers(lead, "dm", theme, cx),
            add: Some(Rc::new(move |paths, _, cx| {
                let _ = add.update(cx, |this, cx| this.direct_hold(paths, cx));
            })),
            menu: Some(crate::shell::organisms::prompt_input::AttachMenu {
                open: dm.attach_menu,
                on_open_change: Rc::new(move |open, _, cx| {
                    let open = *open;
                    let _ = change.update(cx, |this, cx| {
                        this.direct.attach_menu = open;
                        cx.notify();
                    });
                }),
                screenshot: Rc::new(move |_, cx| {
                    let _ = shot.update(cx, |this, cx| this.direct_screenshot(cx));
                }),
            }),
        };
        // Answering a task's message, the line says where it goes ("Sends to Mira in OPN-4").
        let reply = if narrow { None } else { self.direct_reply_line(lead, theme, cx) };
        let who = reply.unwrap_or_else(|| {
            crate::shell::molecules::composer::who_line(
                vec![crate::shell::molecules::foxes::fox_avatar(&lead.name, lead.portrait.as_ref(), 18.0)],
                format!("{} answers", lead.name),
                theme,
            )
            .into_any_element()
        });
        let pad = if narrow { 3.0 } else { 6.0 };
        let frame = {
            use std::hash::{Hash, Hasher};
            let mut rows = std::collections::hash_map::DefaultHasher::new();
            (dm.turns.len(), dm.mails.len(), dm.busy.is_some(), dm.error.is_some()).hash(&mut rows);
            let newest_yours = dm.turns.last().is_some_and(Turn::yours);
            let now = loomfox_core::time::now_secs();
            // No bar here: a conversation has one answer on its way at a time, shown as it comes.
            dm.scroll.frame(&format!("{}/{narrow}", dm.fox), rows.finish(), newest_yours, &[], now, now)
        };
        let page = crate::shell::templates::companies::Page::Direct(dm.fox.clone());
        let place = if narrow { "dm-side" } else { "dm" };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        ScrollArea::new("dm-scroll")
                            .track_scroll(&dm.scroll.handle)
                            .flex_1()
                            .min_h_0()
                            .child(crate::shell::organisms::selectable_text::area(
                                &self.ch.select,
                                place,
                                // One centred column, as the board's (720 wide); beside a channel, the side's width.
                                div().w_full().min_w_0().px(px(pad * 4.0)).py_4().child(
                                    div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().gap(px(24.0)).children(body),
                                ),
                                cx,
                            )),
                    )
                    .children(self.jump_to_latest(&dm.scroll, frame, Some(page), place, theme, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .max_w(px(720.0 + pad * 8.0))
                    .mx_auto()
                    .px(px(pad * 4.0))
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(status)
                    .children(waits)
                    .children(skills)
                    .child(prompt_input("dm", &dm.input, Some(who), dm.busy.is_some(), actions, theme, cx)),
            )
            .into_any_element()
    }

    /// The draft as it stands: not saved yet, its steps (those the last reply changed marked),
    /// and Open in editor, Dry run and Create.
    pub(in crate::shell) fn direct_draft_panel(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dm = &self.direct;
        // The draft's heading: its name, then whether it is saved, in a line under it.
        let note = match &dm.draft {
            Some(draft) if !draft.id.is_empty() => "Saved · updates as you talk; save again to keep them",
            _ => "Not saved yet · updates as you talk",
        };
        let note = probed("dm-draft-note", div().text_sm().text_color(theme.muted_foreground).child(note));
        let Some(draft) = &dm.draft else {
            return panel(theme)
                .w_full()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Workflow draft"))
                .child(note)
                .child(div().text_sm().text_color(theme.muted_foreground).child("Nothing drafted yet. It appears here once there is enough to go on."))
                .into_any_element();
        };
        let boxed = || div().w_full().min_w_0().flex().items_center().gap_3().px_3().py_2().rounded_lg().border_1().border_color(theme.border);
        let changed_pill = |id: String| {
            probed(
                id,
                div()
                    .flex_none()
                    .px_2()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("changed"),
            )
        };
        let when = boxed()
            .child(div().flex_1().min_w_0().text_sm().child(draft.when.label()))
            .child(probed(
                "dm-when-change",
                Button::new("dm-when-change", "Change")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|this, _, window, cx| this.direct_edit(window, cx))),
            ));
        let hired: Vec<&FoxView> = company.profiles.iter().filter(|fox| !fox.pending).collect();
        let steps: Vec<AnyElement> = draft
            .steps
            .iter()
            .enumerate()
            .map(|(ix, step)| {
                let changed = dm.changed.contains(&ix);
                let face = match &step.who {
                    workflow::Who::Worker { id } => company
                        .profile(id)
                        .map(|fox| crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 20.0)),
                    workflow::Who::You => Some(self.user_avatar(20.0, theme)),
                    workflow::Who::ByWhere { options, .. } => (!options.is_empty()).then(|| {
                        // The bots it may go to, overlapping.
                        div()
                            .flex()
                            .children(options.iter().enumerate().map(|(at, id)| {
                                let fox = company.profile(id);
                                let name = fox.map(|fox| fox.name.as_str()).unwrap_or(id);
                                div()
                                    .when(at > 0, |this| this.ml(px(-6.0)))
                                    .child(crate::shell::molecules::foxes::fox_avatar(name, fox.and_then(|fox| fox.portrait.as_ref()), 20.0))
                            }))
                            .into_any_element()
                    }),
                };
                let rule = step_rule(&step.who, &step.rule);
                let title: AnyElement = if dm.editing == Some(ix) {
                    probed(
                        format!("dm-step-input-{ix}"),
                        div().w_full().child(dm.step_input.clone()).on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                this.direct.editing = None;
                                cx.notify();
                            }
                        })),
                    )
                    .into_any_element()
                } else {
                    probed(
                        format!("dm-step-title-{ix}"),
                        div()
                            .id(("dm-step-title", ix))
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_text()
                            .child(step.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| this.direct_rename_start(ix, window, cx))),
                    )
                    .into_any_element()
                };
                let mut who = crate::ui::dropdown_menu::DropdownMenu::new(("dm-who-menu", ix), dm.who_menu == Some(ix))
                    .width(px(220.0))
                    .trigger(probed(
                        format!("dm-who-{ix}"),
                        div()
                            .id(("dm-who", ix))
                            .text_xs()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|this| this.text_color(theme.foreground))
                            .child(who_label(&step.who, company)),
                    ))
                    .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                        this.direct.who_menu = open.then_some(ix);
                        cx.notify();
                    }));
                for fox in &hired {
                    let id = fox.id.clone();
                    let on = step.who == workflow::Who::Worker { id: fox.id.clone() };
                    who = who.item(crate::ui::dropdown_menu::MenuItem::new(fox.name.clone()).checked(on).on_select(cx.listener(
                        move |this, _, _, cx| this.direct_step_edit(workflow_chat::StepEdit::Assign(ix, workflow::Who::Worker { id: id.clone() }), cx),
                    )));
                }
                who = who.item(
                    crate::ui::dropdown_menu::MenuItem::new("You").checked(step.who == workflow::Who::You).on_select(
                        cx.listener(move |this, _, _, cx| this.direct_step_edit(workflow_chat::StepEdit::Assign(ix, workflow::Who::You), cx)),
                    ),
                );
                probed(
                    format!("dm-step-{ix}"),
                    div()
                        .id(("dm-step", ix))
                        .group("dm-step")
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .when(changed, |this| this.border_dashed().border_color(brand::fox_orange()))
                        .when(!changed, |this| this.border_color(theme.border))
                        .child(div().flex_none().w(px(14.0)).pt_0p5().text_xs().font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child((ix + 1).to_string()))
                        .children(face.map(|face| div().flex_none().child(face)))
                        .child(
                            div().flex_1().min_w_0().flex().flex_col().gap_0p5().child(title).child(
                                div()
                                    .flex()
                                    .items_center()
                                    .min_w_0()
                                    .child(who)
                                    .when_some(rule, |this, rule| {
                                        this.child(div().min_w_0().text_xs().text_color(theme.muted_foreground).truncate().child(format!(" · {rule}")))
                                    }),
                            ),
                        )
                        .when(changed, |this| this.child(changed_pill(format!("dm-changed-{ix}"))))
                        .child(probed(
                            format!("dm-step-remove-{ix}"),
                            div()
                                .id(("dm-step-remove", ix))
                                .flex_none()
                                .px_1()
                                .text_sm()
                                .cursor_pointer()
                                .text_color(theme.muted_foreground)
                                .invisible()
                                .group_hover("dm-step", |this| this.visible())
                                .hover(|this| this.text_color(theme.foreground))
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| this.direct_step_edit(workflow_chat::StepEdit::Remove(ix), cx))),
                        )),
                )
                .into_any_element()
            })
            .collect();
        let add = probed(
            "dm-step-add",
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_none().text_sm().text_color(theme.muted_foreground).child("+"))
                .child(div().flex_1().min_w_0().child(dm.add_input.clone())),
        );
        let budget = (draft.budget_per_run > 0.0).then(|| {
            boxed()
                .child(div().flex_1().min_w_0().text_sm().child(format!(
                    "{} a run · pauses and asks you if it goes over",
                    crate::shell::templates::companies::dollars(draft.budget_per_run)
                )))
                .when(dm.budget_changed, |this| this.child(changed_pill("dm-budget-changed".into())))
        });
        let created = dm.created.clone().map(|created| match created {
            Ok(id) => probed(
                "dm-created",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(crate::shell::atoms::changes::fade_in_after("dm-created", div().text_color(theme.muted_foreground).child("Saved to Workflows."), cx))
                    .child(probed(
                        "dm-open",
                        div()
                            .id("dm-open")
                            .cursor_pointer()
                            .text_color(brand::fox_orange())
                            .child("Open")
                            .on_click(cx.listener(move |this, _, window, cx| this.direct_open_saved(&id, window, cx))),
                    )),
            ),
            Err(why) => probed("dm-create-error", div().text_sm().text_color(theme.destructive).child(why)),
        });
        let busy = dm.busy.is_some();
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(probed(
                "dm-dry",
                Button::new("dm-dry", "Dry run")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .disabled(busy || draft.steps.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.direct_dry_run(window, cx))),
            ))
            .child(probed(
                "dm-edit",
                Button::new("dm-edit", "Open in editor")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(|this, _, window, cx| this.direct_edit(window, cx))),
            ))
            .child(div().flex_1())
            .child(probed(
                "dm-create",
                Button::new("dm-create", if draft.id.is_empty() { "Create workflow" } else { "Save workflow" })
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.direct_create(cx))),
            ));
        let card = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(if draft.name.is_empty() { "Untitled workflow".to_string() } else { draft.name.clone() }))
                    .child(note),
            )
            .child(probed("dm-when", when))
            .children(steps)
            .child(add)
            .children(budget)
            .children(dm.step_error.clone().map(|error| probed("dm-step-error", div().text_xs().text_color(brand::fox_orange()).child(error))))
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Click a step to rename it or its bot to change who does it. Open in editor shows this draft on the New workflow page.",
            ))
            .child(actions)
            .children(created);
        let dry = dm.dry.then(|| self.wf_dry_box(theme, cx)).flatten();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(probed("dm-draft", card))
            .children(dry.map(|dry| div().w_full().min_w_0().child(dry)))
            .into_any_element()
    }

    /// Starts renaming step `ix` of the draft in place (↵ keeps it, Esc or a click away drops it).
    fn direct_rename_start(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.direct.draft.as_ref().and_then(|draft| draft.steps.get(ix)) else { return };
        let title = step.title.clone();
        self.direct.editing = Some(ix);
        self.direct.step_input.update(cx, |input, cx| input.set_text(title, window, cx));
        let handle = self.direct.step_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Changes the draft's steps by hand; the lead reads the draft as it stands next time.
    pub(in crate::shell) fn direct_step_edit(&mut self, edit: workflow_chat::StepEdit, cx: &mut Context<Self>) {
        if self.direct.busy.is_some() {
            return;
        }
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        self.direct.who_menu = None;
        match workflow_chat::edit_step(&path, &self.direct.fox, edit) {
            Ok(draft) => {
                self.direct.draft = Some(draft);
                self.direct.changed.clear();
                self.direct.budget_changed = false;
                self.direct.dry = false;
                self.direct.editing = None;
                self.direct.step_error = None;
            },
            Err(error) => self.direct.step_error = Some(error),
        }
        cx.notify();
    }
}

/// What a draft step's line says after who does it: how a one-of-several step picks, else the
/// step's rule; None when there is neither. Only its first line, as the rule may run on.
fn step_rule(who: &workflow::Who, rule: &str) -> Option<String> {
    let text = match who {
        workflow::Who::ByWhere { rule: pick, .. } if !pick.trim().is_empty() => pick.as_str(),
        _ => rule,
    };
    let line = text.trim().lines().next().unwrap_or_default().trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// `text` without its leading @-mention of the lead (by id or name).
fn strip_mention(text: &str, id: &str, name: &str) -> String {
    let mut out = text.trim().to_string();
    for word in [format!("@{id}"), format!("@{name}")] {
        if out.to_lowercase().starts_with(&word.to_lowercase()) {
            out = out[word.len()..].trim_start_matches([',', ':', ' ']).to_string();
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_post_goes_without_its_mention() {
        assert_eq!(strip_mention("@reed every Monday, send the numbers", "reed", "Reed"), "every Monday, send the numbers");
        assert_eq!(strip_mention("@Reed: a weekly report", "reed", "Reed"), "a weekly report");
        assert_eq!(strip_mention("please @reed set it up", "reed", "Reed"), "please @reed set it up");
    }

    #[test]
    fn a_draft_step_says_how_it_picks_else_its_rule() {
        let by = workflow::Who::ByWhere { options: vec!["fern".into(), "wren".into()], rule: "backend fixes go to Fern, shop page to Wren".into() };
        assert_eq!(step_rule(&by, "Fix it").as_deref(), Some("backend fixes go to Fern, shop page to Wren"));
        let one = workflow::Who::Worker { id: "morgan".into() };
        assert_eq!(step_rule(&one, "uses Gmail and Stripe connectors\nthen more").as_deref(), Some("uses Gmail and Stripe connectors"));
        assert_eq!(step_rule(&one, "  "), None);
        let unpicked = workflow::Who::ByWhere { options: vec![], rule: String::new() };
        assert_eq!(step_rule(&unpicked, "Fix it").as_deref(), Some("Fix it"));
    }

    #[test]
    fn short_titles_read_in_capitals() {
        assert_eq!(role_label("ceo"), "CEO");
        assert_eq!(role_label("backend"), "backend");
    }
}
