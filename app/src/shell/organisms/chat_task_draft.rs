//! A new task drafted at the right of a DM, a channel or your notes, as the workflow draft is
//! there: its title, what it is for, its project and who gets it, then Create task. It opens
//! filled in from where you started it (a bot's answer, a note, what you asked the lead, or
//! what you had typed in the box), and nothing is made until you press Create task. Once made,
//! the panel shows the task (the task preview), and where you started it says so as before.

use gpui::{AnyElement, Context, Entity, Focusable, Subscription, Window, div, prelude::*, px};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::tasks_page::{bot_picker, chat_panel, project_picker};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};

/// Where a draft was started, and so what Create task also does there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum DraftFrom {
    /// A note in your notes (or a skill's answer there): Loomfox notes the task under it.
    Note { root: String },
    /// A bot's answer (post `answer`) in a channel's thread: Loomfox notes the task in that
    /// thread, linked to the answer, which then shows the task's card.
    Answer { channel: String, root: String, answer: String },
    /// The lead's DM, making what you asked a task instead of a workflow: the workflow draft goes.
    Dm { lead: String },
    /// + › New task in a box.
    Blank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum DraftMenu {
    Project,
    Bot,
}

/// The task being drafted beside the chat.
pub(in crate::shell) struct TaskDraft {
    pub from: DraftFrom,
    /// The company it was opened in: it is drawn and made there only, never in one switched to.
    pub company: std::path::PathBuf,
    pub title: Entity<TextInput>,
    pub body: Entity<TextInput>,
    /// Its project, by id.
    pub project: Option<String>,
    /// Who gets it: a bot's id, `None` for you.
    pub fox: Option<String>,
    pub menu: Option<DraftMenu>,
    pub busy: bool,
    pub error: Option<String>,
    /// The box it was seeded from (+ › New task) and what it held then: Create task empties
    /// the box if it still holds that, so ↵ doesn't post it too. Cancel leaves it.
    pub composer: Option<(Entity<TextInput>, String)>,
    _submit: Subscription,
}

/// A task's title from `text`: its first line that says something, at most 80 characters.
pub(in crate::shell) fn title_of(text: &str) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().chars().take(80).collect()
}

impl Shell {
    /// Opens the draft beside the chat, filled in: `text`'s first line as the title and all of
    /// it as what it is for, in `project` (else the first listed), for `fox` (`None`: you).
    pub(in crate::shell) fn open_task_draft(&mut self, from: DraftFrom, text: &str, project: Option<String>, fox: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company_path) = self.current_company().map(|company| company.path.clone()) else { return };
        let project = project.or_else(|| {
            let company = self.current_company()?;
            self.listed_projects().first().and_then(|ix| company.projects.get(*ix)).map(|project| project.id.clone())
        });
        let (title_text, body_text) = (title_of(text), text.trim().to_string());
        let title = cx.new(|cx| {
            let mut input = TextInput::new(cx).placeholder(t!("tasks.task_title"));
            input.prefill(title_text, cx);
            input
        });
        let body = cx.new(|cx| {
            let mut input = TextInput::new(cx).multi_line(5).placeholder(t!("tasks.draft_body"));
            input.prefill(body_text, cx);
            input
        });
        // Enter in the title makes it (never mid-composition: the input only submits after).
        let submit = cx.subscribe_in(&title, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Submit(_) = event {
                this.create_task_draft(window, cx);
            }
        });
        window.focus(&title.focus_handle(cx), cx);
        self.ch.task_draft = Some(TaskDraft { from, company: company_path, title, body, project, fox, menu: None, busy: false, error: None, composer: None, _submit: submit });
        // One thing at the right at a time.
        self.ch.thread = None;
        self.ch.proposal = None;
        self.direct.side = None;
        cx.notify();
    }

    /// + › New task in a box: a draft from what is typed there (for the DM's bot in a DM).
    pub(in crate::shell) fn draft_from_box(&mut self, composer: Entity<TextInput>, fox: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = composer.read(cx).text().to_string();
        let project = self.channel_project();
        self.open_task_draft(DraftFrom::Blank, &typed, project, fox, window, cx);
        if let Some(draft) = self.ch.task_draft.as_mut() {
            draft.composer = Some((composer, typed));
        }
    }

    /// The open channel's linked project, if it has one.
    fn channel_project(&self) -> Option<String> {
        let crate::shell::templates::companies::Page::Channel(name) = &self.co.page else { return None };
        self.current_company()?.channels.iter().find(|item| &item.name == name)?.project.clone()
    }

    /// Create task: makes the task as drafted, then does what its start asks (a note under the
    /// post it came from; the lead's workflow draft goes), and closes. The made task's link in
    /// that note opens its page.
    pub(in crate::shell) fn create_task_draft(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(draft) = self.ch.task_draft.as_ref() else { return };
        if draft.company != company.path {
            // Opened in another company: nothing is made here.
            self.ch.task_draft = None;
            cx.notify();
            return;
        }
        if draft.busy {
            return;
        }
        let title = draft.title.read(cx).text().trim().to_string();
        let body = draft.body.read(cx).text().trim().to_string();
        let error = if title.is_empty() {
            Some(t!("tasks.draft_needs_title").into_owned())
        } else if draft.fox.as_deref().is_some_and(|id| company.profile(id).is_none()) {
            Some(t!("tasks.draft_no_bot").into_owned())
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(draft) = self.ch.task_draft.as_mut() {
                draft.error = Some(error);
            }
            cx.notify();
            return;
        }
        // None: the company has no project yet, so the job makes one first.
        let project_path = company.projects.iter().find(|project| Some(&project.id) == draft.project.as_ref()).map(|project| project.path.clone());
        let (company_path, company_name) = (company.path.clone(), company.name.clone());
        let from = draft.from.clone();
        let composer = draft.composer.clone();
        let channel = match &from {
            DraftFrom::Answer { channel, .. } => company.channels.iter().find(|item| &item.name == channel).cloned(),
            _ => None,
        };
        // A task made for you has no bot; one made for a bot is asked by you.
        let new = loomfox_core::task::NewTask { title, body, fox: draft.fox.clone(), by: Some(loomfox_core::fox::GOD.to_string()), ..Default::default() };
        if let Some(draft) = self.ch.task_draft.as_mut() {
            draft.busy = true;
            draft.error = None;
            draft.menu = None;
        }
        if matches!(from, DraftFrom::Dm { .. }) {
            self.direct.making = true;
            self.direct.tasked = None;
        }
        cx.notify();
        let notes_at = company_path.clone();
        let job = cx.background_executor().spawn(async move {
            let project = match project_path {
                Some(path) => loomfox_core::Project::open(path),
                None => loomfox_core::project::for_task(&notes_at, &company_name)?,
            };
            let made = loomfox_core::task::create(&project, &new)?;
            let id = made.id.clone().unwrap_or_else(|| made.key.clone());
            match &from {
                DraftFrom::Note { root } => {
                    loomfox_core::channel::note(&loomfox_core::channel::notes(&notes_at), root, &t!("ch.made_from_note", id = id))?;
                },
                DraftFrom::Answer { root, answer, .. } => {
                    if let Some(channel) = &channel {
                        loomfox_core::channel::note_made_from(channel, root, &t!("ch.made_from_answer", id = id), answer)?;
                    }
                },
                DraftFrom::Dm { .. } | DraftFrom::Blank => {},
            }
            Ok::<_, String>((id, from))
        });
        cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |this, cx| {
                match made {
                    Ok((id, from)) => {
                        if let DraftFrom::Dm { lead } = &from {
                            this.direct.making = false;
                            let dropped = if this.direct.fox == *lead {
                                this.direct_drop_draft(&company_path)
                            } else {
                                loomfox_core::workflow_chat::discard_draft(&company_path, lead)
                            };
                            if this.direct.fox == *lead {
                                this.direct.tasked = Some(dropped.map(|()| id));
                                this.direct_hint(cx);
                            }
                        }
                        // The draft closes; the chat keeps the note, whose link opens the task.
                        this.ch.task_draft = None;
                        // The box it came from empties, unless it was changed since.
                        if let Some((input, seeded)) = composer {
                            input.update(cx, |input, cx| {
                                if input.text().trim() == seeded.trim() {
                                    input.prefill(String::new(), cx);
                                }
                            });
                        }
                    },
                    Err(why) => {
                        this.direct.making = false;
                        if let Some(draft) = this.ch.task_draft.as_mut() {
                            draft.busy = false;
                            draft.error = Some(why);
                        }
                    },
                }
                this.reload(cx);
                this.load_channel(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The draft beside the chat, if one is open.
    pub(in crate::shell) fn chat_task_draft_panel(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.ch.task_draft.as_ref().filter(|draft| draft.company == company.path)?;
        let fox = draft.fox.as_deref().and_then(|id| company.profile(id));
        let title = probed("chat-draft-title", div().w_full().child(draft.title.clone()));
        let body = probed(
            "chat-draft-body",
            div()
                .id("chat-draft-body-box")
                .w_full()
                // ⌘↵ makes it from what it is for.
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" && event.keystroke.modifiers.secondary(cx) {
                        cx.stop_propagation();
                        this.create_task_draft(window, cx);
                    }
                }))
                .child(draft.body.clone()),
        );
        let project = project_picker(
            "chat-draft-project",
            draft.menu == Some(DraftMenu::Project),
            company,
            draft.project.as_deref(),
            |this, open, _| {
                if let Some(draft) = this.ch.task_draft.as_mut() {
                    draft.menu = open.then_some(DraftMenu::Project);
                }
            },
            std::rc::Rc::new(|this: &mut Shell, id: Option<String>, _: &mut Context<Shell>| {
                if let Some(draft) = this.ch.task_draft.as_mut() {
                    draft.project = id;
                    draft.menu = None;
                }
            }),
            theme,
            cx,
        );
        let bot = bot_picker(
            "chat-draft-bot",
            draft.menu == Some(DraftMenu::Bot),
            company,
            fox,
            true,
            |this, open, _| {
                if let Some(draft) = this.ch.task_draft.as_mut() {
                    draft.menu = open.then_some(DraftMenu::Bot);
                }
            },
            std::rc::Rc::new(|this: &mut Shell, id: Option<String>, _: &mut Context<Shell>| {
                if let Some(draft) = this.ch.task_draft.as_mut() {
                    draft.fox = id;
                    draft.menu = None;
                }
            }),
            theme,
            cx,
        );
        let create = probed(
            "chat-draft-create",
            Button::new("chat-draft-create", t!("tasks.create_task").to_string())
                .size(ButtonSize::Sm)
                .rounded_full()
                .disabled(draft.busy)
                .on_click(cx.listener(|this, _, window, cx| this.create_task_draft(window, cx))),
        );
        let cancel = probed(
            "chat-draft-cancel",
            Button::new("chat-draft-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Sm).rounded_full().on_click(cx.listener(|this, _, _, cx| {
                this.ch.task_draft = None;
                cx.notify();
            })),
        );
        let body = div()
            .id("chat-draft-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(crate::shell::templates::companies::PANEL_PAD))
            .flex()
            .flex_col()
            .gap(px(crate::shell::templates::companies::CARD_GAP))
            .child(title)
            .child(body)
            .child(div().flex().flex_wrap().items_center().gap(px(8.0)).child(project).child(bot))
            .children(draft.error.clone().map(|why| probed("chat-draft-error", div().text_sm().text_color(theme.destructive).child(why))))
            .child(div().flex().items_center().gap(px(8.0)).child(create).child(cancel));
        Some(chat_panel(
            "chat-draft",
            t!("tasks.new_task").to_string(),
            cx.listener(|this, _, _, cx| {
                this.ch.task_draft = None;
                cx.notify();
            }),
            body.into_any_element(),
            theme,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::templates::companies::Page;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use loomfox_core::channel::{self, Post};
    use std::path::PathBuf;

    /// A company with Nadia and Theo, a folder project `forge`, and #general (no members, so
    /// a post there goes to both bots) where Theo answered your question in its thread.
    fn root() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        let folder = company.join("projects/forge");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        for (id, name) in [("nadia", "Nadia"), ("theo", "Theo")] {
            std::fs::create_dir_all(company.join(format!("foxes/{id}/memories"))).unwrap();
            std::fs::write(company.join(format!("foxes/{id}/fox.toml")), format!("name = \"{name}\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n")).unwrap();
        }
        std::fs::write(folder.join("project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let general = channel::create(&company, &channel::NewChannel { name: "general".into(), ..Default::default() }).unwrap();
        let ask = Post { id: "p1".into(), ts: "2026-12-21T09:00:00Z".into(), by: GOD_ID.into(), by_name: "You".into(), text: "What's left before the release?".into(), ..Post::default() };
        let answer = Post {
            id: "p2".into(),
            ts: "2026-12-21T09:05:00Z".into(),
            by: "theo".into(),
            by_name: "Theo".into(),
            text: "Write the release checklist\nTests, a changelog line and screenshots.".into(),
            thread: Some("p1".into()),
            ..Post::default()
        };
        let lines = [&ask, &answer].map(|post| serde_json::to_string(post).unwrap()).join("\n");
        std::fs::write(general.messages_file(), format!("{lines}\n")).unwrap();
        // Kept as the app and Theo's session host keep them, so they read as yours and Theo's.
        channel::vouch_on_this_thread();
        for post in [&ask, &answer] {
            channel::keep_vouched(&general, post);
        }
        (dir, root, company)
    }

    const GOD_ID: &str = loomfox_core::fox::GOD;

    fn open(cx: &mut TestAppContext, root: PathBuf) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(crate::shell::COMPANIES_MODE, window, cx);
            shell.open_channel("general", cx);
        });
        cx.run_until_parked();
        (shell, cx)
    }

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn shown(cx: &mut VisualTestContext, name: &'static str) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(name).is_some()
    }

    /// The draft's title, what it is for, project and bot.
    fn drafted(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Option<(String, String, Option<String>, Option<String>)> {
        shell.read_with(cx, |shell, cx| {
            shell.ch.task_draft.as_ref().map(|draft| (draft.title.read(cx).text().to_string(), draft.body.read(cx).text().to_string(), draft.project.clone(), draft.fox.clone()))
        })
    }

    /// + › New task in the channel box, holding `text`.
    fn seed(shell: &mut Shell, text: &str, fox: Option<String>, window: &mut gpui::Window, cx: &mut gpui::Context<Shell>) {
        let composer = shell.ch.composer.clone();
        composer.update(cx, |input, cx| input.prefill(text.to_string(), cx));
        shell.draft_from_box(composer, fox, window, cx);
    }

    fn composer_text(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> String {
        shell.read_with(cx, |shell, cx| shell.ch.composer.read(cx).text().to_string())
    }

    /// + › New task seeds the draft from the box: Create task empties the box (so ↵ doesn't
    /// post it too), Cancel leaves it, and a box changed since keeps what it holds now.
    #[gpui::test]
    fn create_empties_the_box_it_came_from_and_cancel_keeps_it(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        shell.update_in(cx, |shell, window, cx| seed(shell, "Write the release notes", None, window, cx));
        click(cx, "chat-draft-cancel");
        assert_eq!(composer_text(&shell, cx), "Write the release notes", "Cancel leaves the box");
        assert!(tasks(&company).is_empty());
        shell.update_in(cx, |shell, window, cx| seed(shell, "Write the release notes", None, window, cx));
        click(cx, "chat-draft-create");
        assert_eq!(tasks(&company).len(), 1);
        assert_eq!(composer_text(&shell, cx), "", "Create task empties the box");
        // Typed on in the box after opening the draft: Create leaves it.
        shell.update_in(cx, |shell, window, cx| {
            seed(shell, "Tidy the docs", None, window, cx);
            shell.ch.composer.update(cx, |input, cx| input.prefill("Tidy the docs, then ping Theo".to_string(), cx));
        });
        click(cx, "chat-draft-create");
        assert_eq!(tasks(&company).len(), 2);
        assert_eq!(composer_text(&shell, cx), "Tidy the docs, then ping Theo", "a changed box keeps its words");
    }

    fn tasks(company: &std::path::Path) -> Vec<loomfox_core::task::Task> {
        loomfox_core::task::list(&loomfox_core::Project::open(company.join("projects/forge")), &[], &|id: &str| id.to_string())
    }

    fn answer(company: &std::path::Path) -> Post {
        channel::posts(&channel::get(company, "general").unwrap()).into_iter().find(|post| post.id == "p2").unwrap()
    }

    /// Make this a task under Theo's answer opens the draft beside the channel, filled in and
    /// nothing made yet; Create task makes it as drafted, notes it in the thread and shows it.
    #[gpui::test]
    fn an_answer_opens_a_draft_and_create_makes_it_and_shows_it(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        let post = answer(&company);
        shell.update_in(cx, |shell, window, cx| shell.task_from_answer("general", &post, window, cx));
        assert_eq!(
            drafted(&shell, cx),
            Some(("Write the release checklist".into(), "Write the release checklist\nTests, a changelog line and screenshots.".into(), Some("forge".into()), None))
        );
        assert!(shown(cx, "chat-draft"), "the draft beside the channel");
        let (panel, title) = (cx.debug_bounds("chat-draft").unwrap(), cx.debug_bounds("chat-draft-title").unwrap());
        assert!(title.left() >= panel.left() && title.right() <= panel.right(), "the title box inside the panel");
        for part in ["chat-draft-body", "chat-draft-project", "chat-draft-bot", "chat-draft-create", "chat-draft-cancel", "chat-draft-close"] {
            assert!(shown(cx, part), "{part} shown");
        }
        assert_eq!(shell.read_with(cx, |shell, _| shell.co.page.clone()), Page::Channel("general".into()), "the chat stays");
        assert!(tasks(&company).is_empty(), "nothing made until Create task");
        // Theo gets it, then Create task.
        shell.update_in(cx, |shell, _, cx| {
            shell.ch.task_draft.as_mut().unwrap().fox = Some("theo".into());
            cx.notify();
        });
        click(cx, "chat-draft-create");
        let made = tasks(&company);
        assert_eq!(made.len(), 1);
        assert_eq!((made[0].title.as_str(), made[0].fox.as_deref()), ("Write the release checklist", Some("theo")));
        let id = made[0].id.clone().unwrap();
        let noted = channel::posts(&channel::get(&company, "general").unwrap()).into_iter().any(|post| post.thread.as_deref() == Some("p1") && post.text.contains(&id));
        assert!(noted, "Loomfox notes it in the answer's thread");
        assert!(!shown(cx, "chat-draft"), "the draft goes");
        assert!(!shown(cx, "chat-task"), "no task panel takes its place");
        assert_eq!(shell.read_with(cx, |shell, _| shell.co.page.clone()), Page::Channel("general".into()), "the chat stays");
        // The answer shows the task's card, in the channel and in its thread, and offers to make
        // it a task no more.
        assert!(shown(cx, ANSWER_CARD), "the task's card under Theo's answer");
        assert!(shown(cx, "ch-task-id-20000-0"), "its id with the square-check before it");
        assert!(!shown(cx, "ch-chip-0"), "no Make this a task once it has its task");
        open_thread(&shell, cx);
        assert!(shown(cx, "ch-task-10001-0"), "the card under the answer in the thread");
        assert!(!shown(cx, "ch-chip-0"), "nor in the thread");
    }

    /// Theo's answer, the first under your post in the channel: its first task card.
    const ANSWER_CARD: &str = "ch-task-20000-0";

    fn open_thread(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) {
        shell.update_in(cx, |shell, _, cx| {
            shell.ch.thread = Some("p1".into());
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// A task made from an answer: its card follows the task file as the app reads the folder
    /// again on its own (the timer's quiet refresh), with nothing else asking for a redraw.
    #[gpui::test]
    fn the_card_follows_its_task_as_it_moves(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        assert!(shown(cx, "ch-chip-0"), "Make this a task under Theo's answer");
        let post = answer(&company);
        shell.update_in(cx, |shell, window, cx| shell.task_from_answer("general", &post, window, cx));
        click(cx, "chat-draft-create");
        assert!(shown(cx, ANSWER_CARD));
        let badge = |state: &str| format!("badge-{ANSWER_CARD}-{state}").leak() as &'static str;
        assert!(!shown(cx, badge("review")) && !shown(cx, badge("done")));
        let project = loomfox_core::Project::open(company.join("projects/forge"));
        for (status, state) in [(loomfox_core::task::TaskStatus::Review, "review"), (loomfox_core::task::TaskStatus::Done, "done")] {
            loomfox_core::task::set_status(&project, &tasks(&company)[0], status).unwrap();
            shell.update(cx, |shell, cx| shell.refresh_quiet(cx));
            assert!(shown(cx, badge(state)), "the card says {state}");
        }
        // And in the thread, drawn from the same read.
        open_thread(&shell, cx);
        assert!(shown(cx, "badge-ch-task-10001-0-done"));
        assert!(!shown(cx, "ch-chip-0"));
    }

    /// A bot's answer that names a task already under way has its task: no Make this a task.
    #[gpui::test]
    fn an_answer_naming_a_task_under_way_offers_no_make_this_a_task(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let project = loomfox_core::Project::open(company.join("projects/forge"));
        let made = loomfox_core::task::create(&project, &loomfox_core::task::NewTask { title: "Research forge".into(), ..Default::default() }).unwrap();
        let id = made.id.clone().unwrap();
        let general = channel::get(&company, "general").unwrap();
        let said = Post {
            id: "p3".into(),
            ts: "2026-12-21T09:10:00Z".into(),
            by: "theo".into(),
            by_name: "Theo".into(),
            text: format!("{id} has what I found."),
            thread: Some("p1".into()),
            ..Post::default()
        };
        std::fs::OpenOptions::new().append(true).open(general.messages_file()).and_then(|mut file| std::io::Write::write_all(&mut file, format!("{}\n", serde_json::to_string(&said).unwrap()).as_bytes())).unwrap();
        channel::keep_vouched(&general, &said);
        let (shell, cx) = open(cx, root);
        open_thread(&shell, cx);
        assert!(shown(cx, "ch-chip-0"), "a task still to do: it may still be made one");
        loomfox_core::task::set_status(&project, &made, loomfox_core::task::TaskStatus::Done).unwrap();
        shell.update(cx, |shell, cx| shell.refresh_quiet(cx));
        assert!(!shown(cx, "ch-chip-0"), "its task is done: nothing to make");
    }

    /// A draft opened in one company is never made in another: switching companies closes it,
    /// and a draft that outlived a switch anyway is refused, so nothing lands in the new one.
    #[gpui::test]
    fn switching_companies_with_a_draft_open_makes_nothing_there(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        // A second company, Zed, with its own forge project and a bot called Theo too.
        let other = root.join("globes/demo/companies/zed");
        std::fs::create_dir_all(other.join("projects/forge")).unwrap();
        std::fs::write(other.join("company.toml"), "name = \"Zed\"\nprefix = \"ZED\"\n").unwrap();
        std::fs::create_dir_all(other.join("foxes/theo/memories")).unwrap();
        std::fs::write(other.join("foxes/theo/fox.toml"), "name = \"Theo\"\nrole = \"\"\nreports_to = \"GOD\"\nmodel = \"\"\n").unwrap();
        std::fs::write(other.join("projects/forge/project.toml"), "name = \"forge\"\nkind = \"folder\"\n").unwrap();
        let (shell, cx) = open(cx, root);
        let (here, there) = shell.read_with(cx, |shell, _| {
            let at = |path: &PathBuf| shell.companies.iter().position(|item| &item.path == path).unwrap();
            (at(&company), at(&other))
        });
        let open_draft = |shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext| {
            shell.update_in(cx, |shell, window, cx| {
                shell.select_company(here, window, cx);
                shell.open_channel("general", cx);
                seed(shell, "Ship the release", Some("theo".into()), window, cx);
            });
            cx.run_until_parked();
            assert!(drafted(shell, cx).is_some(), "a draft is open in Opensource");
        };
        // Switching companies closes it.
        open_draft(&shell, cx);
        shell.update_in(cx, |shell, window, cx| shell.select_company(there, window, cx));
        cx.run_until_parked();
        assert!(drafted(&shell, cx).is_none(), "the switch closes the draft");
        assert!(!shown(cx, "chat-draft"));
        // A draft that outlives a switch anyway is not drawn, and Create makes nothing anywhere.
        open_draft(&shell, cx);
        shell.update_in(cx, |shell, window, cx| {
            shell.company = there;
            shell.create_task_draft(window, cx);
        });
        cx.run_until_parked();
        assert!(drafted(&shell, cx).is_none(), "refused and closed");
        assert!(tasks(&other).is_empty(), "nothing made in Zed");
        assert!(tasks(&company).is_empty(), "nor in Opensource");
    }

    /// A company with no project still gets its task: a project named after the company is
    /// made for it, and the task goes there.
    #[gpui::test]
    fn a_company_with_no_project_gets_one_for_the_task(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        std::fs::remove_dir_all(company.join("projects/forge")).unwrap();
        let (shell, cx) = open(cx, root);
        shell.update_in(cx, |shell, window, cx| seed(shell, "Ship an app", Some("theo".into()), window, cx));
        assert_eq!(drafted(&shell, cx).map(|draft| draft.2), Some(None), "no project to pick");
        click(cx, "chat-draft-create");
        assert!(!shown(cx, "chat-draft-error"));
        let made = loomfox_core::project::listed(&company);
        assert_eq!(made.iter().map(|project| project.name.as_str()).collect::<Vec<_>>(), ["Opensource"]);
        let tasks = loomfox_core::task::list(&made[0], &[], &|id: &str| id.to_string());
        assert_eq!(tasks.iter().map(|task| (task.title.as_str(), task.fox.as_deref())).collect::<Vec<_>>(), [("Ship an app", Some("theo"))]);
    }

    /// A bot that isn't in the company can't be given the task.
    #[gpui::test]
    fn a_bot_from_elsewhere_is_refused(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        shell.update_in(cx, |shell, window, cx| seed(shell, "Ship the release", Some("mallory".into()), window, cx));
        click(cx, "chat-draft-create");
        assert!(shown(cx, "chat-draft-error"), "says the bot isn't here");
        assert!(tasks(&company).is_empty());
    }

    /// Enter in the title makes it; with no title nothing is made and the panel says why.
    #[gpui::test]
    fn enter_in_the_title_makes_it_and_an_empty_title_says_why(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        shell.update_in(cx, |shell, window, cx| seed(shell, "", None, window, cx));
        assert_eq!(drafted(&shell, cx).map(|draft| draft.2), Some(Some("forge".into())), "the first project");
        click(cx, "chat-draft-create");
        assert!(shown(cx, "chat-draft-error"), "says it needs a title");
        assert!(tasks(&company).is_empty());
        // The title has focus on open: type and press Enter.
        shell.update_in(cx, |shell, window, cx| {
            let title = shell.ch.task_draft.as_ref().unwrap().title.clone();
            window.focus(&title.focus_handle(cx), cx);
        });
        cx.simulate_input("Tidy the docs");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let made = tasks(&company);
        assert_eq!(made.iter().map(|task| task.title.as_str()).collect::<Vec<_>>(), ["Tidy the docs"]);
        assert_eq!(made[0].fox, None, "yours: no bot picked");
    }

    /// The draft and the other things at the right take turns: a thread or a task touched
    /// replaces it, Cancel closes it, and another channel opens without it.
    #[gpui::test]
    fn it_takes_turns_with_a_thread_and_a_task(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        let post = answer(&company);
        shell.update_in(cx, |shell, window, cx| shell.task_from_answer("general", &post, window, cx));
        let replies = cx.debug_bounds("ch-replies-0").expect("the question's replies");
        cx.simulate_click(replies.origin + gpui::point(gpui::px(8.0), replies.size.height / 2.0), Modifiers::default());
        cx.run_until_parked();
        assert!(shell.read_with(cx, |shell, _| shell.ch.thread.is_some() && shell.ch.task_draft.is_none()), "the thread replaces the draft");
        shell.update_in(cx, |shell, window, cx| shell.task_from_answer("general", &post, window, cx));
        assert!(shell.read_with(cx, |shell, _| shell.ch.thread.is_none()), "and the draft the thread");
        click(cx, "chat-draft-cancel");
        assert!(!shown(cx, "chat-draft"), "Cancel closes it");
        shell.update_in(cx, |shell, window, cx| shell.task_from_answer("general", &post, window, cx));
        shell.update_in(cx, |shell, _, cx| {
            channel::create(&shell.current_company().unwrap().path, &channel::NewChannel { name: "random".into(), ..Default::default() }).unwrap();
            shell.reload(cx);
        });
        cx.run_until_parked();
        shell.update_in(cx, |shell, _, cx| shell.open_channel("random", cx));
        assert!(!shown(cx, "chat-draft"), "another channel opens without it");
    }

    /// A note's Make a task drafts it beside your notes; once made, Loomfox notes it under
    /// the note.
    #[gpui::test]
    fn a_note_drafts_it_and_create_notes_it_under_the_note(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        let note = Post { id: "n1".into(), ts: "2026-12-21T09:00:00Z".into(), by: GOD_ID.into(), text: "Call the printer about the flyers".into(), ..Post::default() };
        let notes = channel::notes(&company);
        std::fs::create_dir_all(&notes.dir).unwrap();
        std::fs::write(notes.messages_file(), format!("{}\n", serde_json::to_string(&note).unwrap())).unwrap();
        shell.update_in(cx, |shell, window, cx| {
            shell.open_notes(cx);
            shell.task_from_note(&note, window, cx);
        });
        assert_eq!(drafted(&shell, cx).map(|draft| draft.0), Some("Call the printer about the flyers".into()));
        assert!(shown(cx, "chat-draft"), "beside your notes");
        click(cx, "chat-draft-create");
        let id = tasks(&company)[0].id.clone().unwrap();
        let noted = channel::posts(&channel::notes(&company)).into_iter().any(|post| post.thread.as_deref() == Some("n1") && post.text.contains(&id));
        assert!(noted, "noted under the note");
    }

    /// Make it a task instead in a DM drafts it for that bot, beside the conversation; Create
    /// task makes it for the bot, closes, and the DM says it was made.
    #[gpui::test]
    fn a_dm_drafts_it_for_its_bot(cx: &mut TestAppContext) {
        let (_dir, root, company) = root();
        let (shell, cx) = open(cx, root);
        shell.update_in(cx, |shell, window, cx| {
            shell.open_direct("nadia".into(), cx);
            shell.direct.asked = Some("Send the weekly numbers every Monday".into());
            shell.direct_make_task(window, cx);
        });
        assert_eq!(drafted(&shell, cx).map(|draft| draft.3), Some(Some("nadia".into())), "for the DM's bot");
        assert!(shown(cx, "chat-draft"), "beside the DM");
        click(cx, "chat-draft-create");
        let made = tasks(&company);
        assert_eq!((made[0].title.as_str(), made[0].fox.as_deref()), ("Send the weekly numbers every Monday", Some("nadia")));
        assert!(!shown(cx, "chat-draft") && !shown(cx, "chat-task"), "the draft closes, no task panel in its place");
        assert_eq!(shell.read_with(cx, |shell, _| shell.direct.tasked.clone()), Some(Ok(made[0].id.clone().unwrap())), "the DM says it was made");
    }
}
