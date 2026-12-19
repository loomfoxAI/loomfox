//! What a bot's chat answer asked for ([`loomfox_core::chat_actions`]), carried out and shown:
//! a card under the answer, one row per task ("Made KTS-12 for Mira · started", "waits for
//! KTS-12") with Open and Stop or Start, Make these tasks for a proposal (its briefs, projects,
//! assignees and what each waits for shown first, as the bot wrote them), and Hire, Fire or
//! Make lead to open. Hire, fire and lead always end with the user's press there.
//!
//! Every action is tied to the company it was asked in ([`Place::company`]): an answer that
//! lands after you switched company only makes its tasks there (data, no sessions, no pages)
//! and says so. Presses are kept in a ledger in the app's own state folder
//! ([`chat_actions::ledger_dir`]), never in a folder a bot can write.

use std::path::PathBuf;

use gpui::{AnyElement, Context, FontWeight, Window, div, prelude::*, px};
use loomfox_core::chat_actions::{self, Acted, Action, Ledger, Made, Opens, TaskAsk};
use loomfox_core::task::TaskStatus;

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Where an answer was given: the company it was asked in, the bot that gave it, and the
/// channel (None: the bot's DM).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Place {
    pub company: PathBuf,
    pub bot: String,
    pub channel: Option<String>,
}

impl Place {
    pub fn dm(company: PathBuf, bot: &str) -> Place {
        Place { company, bot: bot.to_string(), channel: None }
    }

    pub fn channel(company: PathBuf, bot: &str, channel: &str) -> Place {
        Place { company, bot: bot.to_string(), channel: Some(channel.to_string()) }
    }

    /// The chat's ledger folder, in the app's state.
    pub fn ledger_dir(&self) -> Option<PathBuf> {
        let chat = match &self.channel {
            Some(name) => format!("ch-{name}"),
            None => format!("dm-{}", self.bot),
        };
        chat_actions::ledger_dir(&self.company, &chat)
    }

    pub fn ledger(&self) -> Ledger {
        self.ledger_dir().map(|dir| Ledger::read(&dir)).unwrap_or_default()
    }
}

/// What a channel post's block asks for, checked against the company as the bot that posted it:
/// a proposal only (nothing in a channel runs without your press), or why it was refused.
pub(in crate::shell) fn channel_acted(company: &std::path::Path, by: &str, json: &str) -> Acted {
    let Some(open) = loomfox_core::Company::open(company) else { return Acted::default() };
    match chat_actions::parse(json, &chat_actions::Roster::of(&open, by)) {
        Ok(actions) => {
            let mut acted = Acted::default();
            for action in actions {
                match action {
                    Action::Tasks { tasks } => acted.proposed = tasks,
                    other => acted.opens.push(other),
                }
            }
            acted
        },
        Err(why) => Acted { error: Some(why), ..Acted::default() },
    }
}

/// Where a made task stands now, as the company shows it: its live status, whether a run of
/// its is live (its program may still run), and whether a task it waits for isn't done.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::shell) struct Live {
    /// None: the task isn't listed (yet).
    pub status: Option<TaskStatus>,
    pub running: bool,
    pub blocked: bool,
}

/// A task row's line: who it is for, then where it stands now (in review, done, started,
/// doing, waiting, to do) or why it didn't start. The task's live status wins over what the
/// card's start said.
pub(in crate::shell) fn made_line(made: &Made, name: &str, start: Option<&Result<u32, String>>, live: Live) -> String {
    let Some(id) = &made.id else {
        return t!("chat.not_made", title = made.title, why = made.error.clone().unwrap_or_default()).into_owned();
    };
    let state = match (live.status, start) {
        (Some(TaskStatus::Review), _) => t!("chat.in_review").into_owned(),
        (Some(TaskStatus::Done), _) => t!("chat.done").into_owned(),
        (Some(TaskStatus::Discarded), _) => t!("chat.discarded").into_owned(),
        (_, _) if live.running => t!("chat.started").into_owned(),
        // Held at its folder: the task is Doing, as the task list says, and starts on Allow.
        (_, Some(Err(why))) if held(why) => t!("chat.held_doing", why = why.trim_end_matches('.')).into_owned(),
        // Under way, its run over or not seen yet: Doing, as the task list says.
        (Some(TaskStatus::Doing), _) | (None, Some(Ok(_))) => t!("chat.doing").into_owned(),
        (_, Some(Err(why))) => t!("chat.not_started", why = why.trim_end_matches('.')).into_owned(),
        _ if live.blocked || (live.status.is_none() && !made.waits_for.is_empty()) => t!("chat.waits_for", ids = made.waits_for.join(", ")).into_owned(),
        _ => t!("chat.to_do").into_owned(),
    };
    t!("chat.made", id = id, name = name, state = state).into_owned()
}

/// The row's buttons besides Open: Stop only while a run of the task is live, Start only while
/// it is To do, waits for nothing open and isn't starting or held already.
pub(in crate::shell) fn row_buttons(made: &Made, start: Option<&Result<u32, String>>, live: Live) -> (bool, bool) {
    let stop = live.running && matches!(start, Some(Ok(_)));
    let held = matches!(start, Some(Err(why)) if held(why));
    let todo = live.status.is_none_or(|status| status == TaskStatus::Todo);
    let blocked = live.blocked || (live.status.is_none() && !made.waits_for.is_empty());
    // You asked to start it and it hasn't yet: it is starting now.
    let starting = made.to_start && start.is_none();
    let start = !live.running && !held && todo && !blocked && !starting && !matches!((live.status, start), (None, Some(Ok(_))));
    (stop, start)
}

/// Whether a start was held for its folder's Allow in Needs you ([`crate::host::summon::HELD`]):
/// the task moved to Doing and its run starts once you allow, so there is nothing to press again.
pub(in crate::shell) fn held(why: &str) -> bool {
    why.contains(crate::host::summon::HELD)
}

/// Why a start was refused.
#[derive(Debug, PartialEq)]
pub(in crate::shell) enum Refused {
    /// The task's title or brief changed since the card showed it: these are the live ones,
    /// to show and press Start on again.
    Changed(String, String),
    Other(String),
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused::Other(why)
    }
}

/// Whether task `made` may still start as the card says: the task is there, still for the same
/// bot, in a project of this company, that bot is hired and unpaused here now, and its title and
/// brief are still `shown` (what you saw when you pressed Start).
pub(in crate::shell) fn check_start(open: &loomfox_core::Company, made: &Made, shown: &(String, String)) -> Result<(loomfox_core::Project, loomfox_core::task::Task), Refused> {
    let gone = || Refused::Other(t!("chat.gone").into_owned());
    let id = made.id.as_deref().ok_or_else(gone)?;
    let roster = chat_actions::Roster::of(open, &made.assignee);
    if !roster.projects.iter().any(|project| project == &made.project) {
        return Err(gone());
    }
    match roster.bots.iter().find(|bot| bot.id == made.assignee) {
        Some(bot) if bot.available => {},
        Some(bot) => return Err(Refused::Other(t!("chat.paused", name = bot.name).into_owned())),
        None => return Err(gone()),
    }
    let project = open.projects().into_iter().find(|project| project.id == made.project).ok_or_else(gone)?;
    let task = loomfox_core::task::get(&project, &[], id)?;
    if task.fox.as_deref() != Some(made.assignee.as_str()) {
        return Err(t!("chat.reassigned").into_owned().into());
    }
    if (task.title.trim(), task.body.trim()) != (shown.0.trim(), shown.1.trim()) {
        return Err(Refused::Changed(task.title.clone(), task.body.clone()));
    }
    Ok((project, task))
}

impl Shell {
    /// After an answer in a DM asked in company `place.company`: starts the tasks you asked to
    /// start (through the guarded path) and opens the Hire page, the Fire confirm or Make lead an
    /// action asks for. If you have moved to another company since, nothing starts or
    /// opens: the tasks stay made there, and a line says so.
    pub(in crate::shell) fn chat_after_answer(&mut self, place: Place, acted: Option<&Acted>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(acted) = acted else { return };
        if self.current_company().is_none_or(|company| company.path != place.company) {
            self.chat_elsewhere(&place, acted, cx);
            return;
        }
        for made in acted.made.iter().filter(|made| made.to_start) {
            // Just made from this answer: what it says is what you asked for.
            let shown = (made.title.clone(), made.brief.clone());
            self.chat_start(place.clone(), made.clone(), shown, cx);
        }
        // Only while you are still in the conversation. Fire and Make lead open their confirm
        // sheet over it; nothing changes until you confirm there.
        let shown = matches!(&self.co.page, crate::shell::templates::companies::Page::Direct(open) if *open == place.bot) || self.direct.side.is_some();
        if let Some(opens) = acted.opens.iter().find_map(Action::opens).filter(|_| shown) {
            self.chat_open(&place, opens, window, cx);
        }
    }

    /// An answer that landed in another company than the one on screen: its tasks are made
    /// there, nothing started, and this says so ("Reed made 2 tasks in Forge").
    pub(in crate::shell) fn chat_elsewhere(&mut self, place: &Place, acted: &Acted, cx: &mut Context<Self>) {
        let made = acted.made.iter().filter(|made| made.id.is_some()).count();
        if made == 0 {
            return;
        }
        let company = self.companies.iter().find(|company| company.path == place.company);
        let name = company.and_then(|company| company.profile(&place.bot)).map(|fox| fox.name.clone()).unwrap_or_else(|| place.bot.clone());
        let where_ = company.map(|company| company.name.clone()).unwrap_or_default();
        let line = if made == 1 { t!("chat.made_elsewhere_one", name = name, company = where_) } else { t!("chat.made_elsewhere", name = name, count = made, company = where_) };
        self.flash(line.into_owned(), cx);
    }

    /// Opens what an action asks for: the Hire page filled in, the Fire confirm, Make lead.
    /// Only in the company it was asked in.
    pub(in crate::shell) fn chat_open(&mut self, place: &Place, opens: Opens, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_company().is_none_or(|company| company.path != place.company) {
            return;
        }
        match opens {
            // Straight to Make it yours (Name, Role, Reports to), as filled in from the chat.
            Opens::Hire { name, role, reports_to, brief } => self.open_hire_filled(name, role, reports_to, brief, window, cx),
            // The Fire confirm and Make lead sheets: the user decides there.
            Opens::Fire { bot, successor } => self.open_fire_from_chat(&bot, successor.as_deref(), cx),
            Opens::Lead { bot } => self.open_make_lead(Some(bot), cx),
        }
    }

    /// Makes a proposal's tasks (not started; each row then has Start), from the bot that
    /// proposed them, kept in the ledger.
    fn chat_make(&mut self, place: Place, turn: String, asks: Vec<TaskAsk>, cx: &mut Context<Self>) {
        let Some(dir) = place.ledger_dir() else { return };
        let job = cx.background_executor().spawn(async move {
            let open = loomfox_core::Company::open(&place.company).ok_or_else(|| t!("chat.gone").into_owned())?;
            // Checked again against the company as it is now.
            let json = serde_json::json!({ "tasks": asks.iter().map(|ask| serde_json::json!({
                "title": ask.title, "brief": ask.brief, "assignee": ask.assignee, "project": ask.project, "waits_for": ask.waits_for,
            })).collect::<Vec<_>>() });
            let Some(Action::Tasks { tasks }) = chat_actions::parse(&json.to_string(), &chat_actions::Roster::of(&open, &place.bot))?.into_iter().next() else {
                return Err(t!("chat.gone").into_owned());
            };
            let made = chat_actions::make_tasks(&open, &place.bot, &tasks, false);
            chat_actions::record_made(&dir, &turn, &made)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.chat_done(result.err(), cx));
        })
        .detach();
    }

    /// Starts task `made` through the guarded path ([`loomfox_host::decided::start_task`]), off
    /// the UI thread, after [`check_start`], and keeps how it went in the ledger. `shown` is
    /// the title and brief the card showed when you pressed (taken on the UI thread, from the
    /// ledger it was drawn from): the run starts only while the task still says exactly that.
    /// A press while its start is under way is ignored.
    pub(in crate::shell) fn chat_start(&mut self, place: Place, made: Made, shown: (String, String), cx: &mut Context<Self>) {
        if self.current_company().is_none_or(|company| company.path != place.company) {
            return;
        }
        let Some(dir) = place.ledger_dir() else { return };
        let Some(id) = made.id.clone() else { return };
        let key = format!("{}\u{0}{id}", place.company.display());
        if !self.direct.starting.insert(key.clone()) {
            return;
        }
        let job = cx.background_executor().spawn(async move {
            let approved = chat_actions::snapshot(&shown.0, &shown.1);
            let started = (|| {
                let open = loomfox_core::Company::open(&place.company).ok_or_else(|| t!("chat.gone").into_owned())?;
                let (project, task) = match check_start(&open, &made, &shown) {
                    Ok(found) => found,
                    // Changed since: the card shows the live text next, and waits for another press.
                    Err(Refused::Changed(title, brief)) => {
                        chat_actions::record_live(&dir, &id, &title, &brief)?;
                        return Err(t!("chat.changed").into_owned());
                    },
                    Err(Refused::Other(why)) => return Err(why),
                };
                // You asked for it: you are who started it; the task's origin stays the bot.
                let work = loomfox_core::decided::Work {
                    project,
                    task,
                    assignee: made.assignee.clone(),
                    by: Some(loomfox_core::fox::GOD.to_string()),
                    channel: place.channel.clone(),
                    approved: Some(shown.clone()),
                };
                let globe = loomfox_core::worker::globe_of(&open.path).unwrap_or_default();
                let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
                let host = || crate::host::shared().ok_or_else(|| t!("co.no_host").into_owned());
                crate::host::decided::start_task(host, &claude_json, &open, &work, |worker| crate::host::summon::agent_for(&globe, &open, worker))
            })();
            match started {
                // Not recorded as a start: the row keeps its Start button for the new text.
                Err(why) if why == t!("chat.changed") => Err(why),
                started => chat_actions::record_start(&dir, &id, Some(&approved), &started),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.direct.starting.remove(&key);
                this.chat_done(result.err(), cx);
            });
        })
        .detach();
    }

    /// Stop on a started task: ends its run's session, once the run is checked to be that task's.
    fn chat_stop(&mut self, place: &Place, run: u32, task: String, cx: &mut Context<Self>) {
        if self.current_company().is_none_or(|company| company.path != place.company) {
            return;
        }
        let path = place.company.clone();
        let Some(host) = crate::host::shared() else {
            self.co.error = Some(t!("co.no_host_stop").into());
            cx.notify();
            return;
        };
        let job = cx.background_executor().spawn(async move {
            let open = loomfox_core::Company::open(&path).ok_or_else(|| t!("chat.gone").into_owned())?;
            let found = loomfox_core::dispatch::get(&open, run).ok_or_else(|| t!("co.session_ended").into_owned())?;
            if found.task.as_deref() != Some(task.as_str()) {
                return Err(t!("chat.not_that_run").into_owned());
            }
            let file = found.session_file.to_string_lossy().into_owned();
            let sessions = host.list().map_err(|error| error.to_string())?;
            let ids: Vec<u64> =
                sessions.iter().filter(|info| info.exited.is_none() && info.meta.get("session").and_then(|v| v.as_str()) == Some(file.as_str())).map(|info| info.id).collect();
            if ids.is_empty() {
                return Err(t!("co.session_ended").into_owned());
            }
            for id in ids {
                host.kill_session(id).map_err(|error| error.to_string())?;
            }
            Ok(())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.chat_done(result.err(), cx));
        })
        .detach();
    }

    /// After a make, start or stop: the ledgers read again, and what went wrong shown.
    fn chat_done(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if let Some(path) = self.current_company().map(|company| company.path.clone()) {
            if self.direct.company == path {
                self.direct.ledger = Place::dm(path.clone(), &self.direct.fox).ledger();
            }
            if let Some(data) = self.ch.data.as_mut() {
                data.ledger = Place::channel(path, "", &data.name).ledger();
            }
        }
        if let Some(error) = error {
            self.co.error = Some(error);
        }
        self.reload(cx);
        cx.notify();
    }

    /// The card under an answer: its tasks, its proposal, what it opens, or why it couldn't act.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn acted_card(&self, key: &str, place: Place, turn: &str, acted: &Acted, ledger: &Ledger, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let company = self.current_company()?;
        let name_of = |id: &str| company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(why) = &acted.error {
            rows.push(probed(format!("{key}-refused"), div().text_sm().text_color(theme.destructive).child(t!("chat.refused", why = why).into_owned())));
        }
        let made = ledger.made_for(turn, acted);
        let bot = name_of(&place.bot);
        if !made.is_empty() {
            rows.push(div().text_xs().text_color(theme.muted_foreground).child(t!("chat.made_by", name = bot).into_owned()).into_any_element());
        }
        // Each made task as the company lists it now: its status, a live run, open waits.
        let live_of = |item: &Made| -> Live {
            let Some(id) = item.id.as_deref() else { return Live::default() };
            let in_project = |row: &&crate::data::WorktreeRow| company.projects.get(row.project).is_some_and(|project| project.id == item.project);
            let task = company.task_rows().chain(company.cancelled_rows.iter()).filter(in_project).filter_map(|row| row.task.as_ref()).find(|task| task.id.as_deref() == Some(id) || task.key == id);
            let Some(task) = task else { return Live::default() };
            let running = company.home.runs.iter().any(|run| run.reachable && run.project == item.project && run.task_key.as_deref() == Some(task.key.as_str()));
            let done = |dep: &String| company.task_rows().filter_map(|row| row.task.as_ref()).any(|other| other.id.as_ref() == Some(dep) && matches!(other.status, TaskStatus::Done | TaskStatus::Discarded));
            Live { status: Some(task.status), running, blocked: !task.deps.iter().all(done) }
        };
        for (n, item) in made.iter().enumerate() {
            let start = item.id.as_ref().and_then(|id| ledger.starts.get(id));
            let live = live_of(item);
            let line = made_line(item, &name_of(&item.assignee), start, live);
            let mut row = div().flex().items_center().gap_2().child(div().flex_1().min_w_0().text_sm().child(line));
            if let Some(id) = item.id.clone() {
                let project = item.project.clone();
                row = row.child(probed(
                    format!("{key}-open-{n}"),
                    Button::new(gpui::SharedString::from(format!("{key}-open-{n}")), t!("chat.open").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(
                        move |this, _, window, cx| this.open_task_by_ref(&project, &id, window, cx),
                    )),
                ));
                let (stop, start_button) = row_buttons(item, start, live);
                if let (true, Some(Ok(run))) = (stop, start) {
                    let (run, task, place) = (*run, item.id.clone().unwrap_or_default(), place.clone());
                    row = row.child(probed(
                        format!("{key}-stop-{n}"),
                        Button::new(gpui::SharedString::from(format!("{key}-stop-{n}")), t!("chat.stop").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(cx.listener(move |this, _, _, cx| this.chat_stop(&place, run, task.clone(), cx))),
                    ));
                }
                if start_button {
                    // What the card shows now is what this press approves.
                    let (place, item, shown) = (place.clone(), item.clone(), ledger.shown(item));
                    row = row.child(probed(
                        format!("{key}-start-{n}"),
                        Button::new(gpui::SharedString::from(format!("{key}-start-{n}")), t!("chat.start").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(cx.listener(move |this, _, _, cx| this.chat_start(place.clone(), item.clone(), shown.clone(), cx))),
                    ));
                }
            }
            rows.push(row.into_any_element());
        }
        if made.is_empty() && !acted.proposed.is_empty() {
            rows.push(div().text_xs().text_color(theme.muted_foreground).child(t!("chat.suggests", name = bot).into_owned()).into_any_element());
            for ask in &acted.proposed {
                rows.push(div().text_sm().child(t!("chat.proposed", title = ask.title, name = name_of(&ask.assignee)).into_owned()).into_any_element());
            }
        }
        // What you would make or start, in full, as the bot wrote it: open until you close it.
        let details: Vec<(String, String, String, String, Vec<String>)> = if made.is_empty() {
            acted
                .proposed
                .iter()
                .map(|ask| (ask.title.clone(), ask.brief.clone(), name_of(&ask.assignee), ask.project.clone(), ask.waits_for.iter().filter_map(|n| acted.proposed.get(*n)).map(|before| before.title.clone()).collect()))
                .collect()
        } else {
            made
                .iter()
                .filter(|item| item.id.is_some())
                .map(|item| {
                    let (title, brief) = ledger.shown(item);
                    (title, brief, name_of(&item.assignee), item.project.clone(), item.waits_for.clone())
                })
                .collect()
        };
        if !details.is_empty() {
            let shut = self.direct.shut.contains(key);
            let toggle = key.to_string();
            rows.push(probed(
                format!("{key}-details"),
                div()
                    .id(gpui::SharedString::from(format!("{key}-details")))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|this| this.text_color(theme.foreground))
                    .child(if shut { t!("chat.details_show", name = bot) } else { t!("chat.details_hide", name = bot) }.into_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.direct.shut.remove(&toggle) {
                            this.direct.shut.insert(toggle.clone());
                        }
                        cx.notify();
                    })),
            ));
            if !shut {
                for (title, brief, who, project, waits) in details {
                    let mut facts = vec![t!("chat.for", name = who).into_owned(), t!("chat.in_project", project = project).into_owned()];
                    if !waits.is_empty() {
                        facts.push(t!("chat.waits_for", ids = waits.join(", ")).into_owned());
                    }
                    rows.push(
                        div()
                            .pl_3()
                            .border_l_1()
                            .border_color(theme.border)
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(facts.join(" · ")))
                            .children((!brief.is_empty()).then(|| div().text_sm().child(brief)))
                            .into_any_element(),
                    );
                }
            }
        }
        if made.is_empty() && !acted.proposed.is_empty() {
            let (asks, turn, place) = (acted.proposed.clone(), turn.to_string(), place.clone());
            rows.push(
                div()
                    .flex()
                    .child(probed(
                        format!("{key}-make"),
                        Button::new(format!("{key}-make"), t!("chat.make_these").to_string())
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, _, cx| this.chat_make(place.clone(), turn.clone(), asks.clone(), cx))),
                    ))
                    .into_any_element(),
            );
        }
        for (n, action) in acted.opens.iter().enumerate() {
            let Some(opens) = action.opens() else { continue };
            let page_place = place.clone();
            let (line, button) = match &opens {
                Opens::Hire { name, .. } => (t!("chat.hire_line", name = name).into_owned(), t!("chat.hire_open").into_owned()),
                Opens::Fire { bot, .. } => (t!("chat.fire_line", name = name_of(bot)).into_owned(), t!("chat.fire_open").into_owned()),
                Opens::Lead { bot } => (t!("chat.lead_line", name = name_of(bot)).into_owned(), t!("chat.lead_open").into_owned()),
            };
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_sm().child(line))
                    .child(probed(
                        format!("{key}-page-{n}"),
                        Button::new(gpui::SharedString::from(format!("{key}-page-{n}")), button)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(cx.listener(move |this, _, window, cx| this.chat_open(&page_place, opens.clone(), window, cx))),
                    ))
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            return None;
        }
        Some(probed(
            key.to_string(),
            div()
                .w_full()
                .max_w(px(560.0))
                .flex()
                .flex_col()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .font_weight(FontWeight::NORMAL)
                .children(rows),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kitsune(root: &std::path::Path) -> PathBuf {
        let company = root.join("kitsune");
        std::fs::create_dir_all(company.join("projects/website")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune\"\n").unwrap();
        std::fs::write(company.join("projects/website/project.toml"), "name = \"website\"\nkind = \"folder\"\n").unwrap();
        for (id, extra) in [("reed", ""), ("mira", ""), ("wren", "paused_reason = \"budget\"\n")] {
            std::fs::create_dir_all(company.join("foxes").join(id)).unwrap();
            std::fs::write(company.join("foxes").join(id).join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n{extra}")).unwrap();
        }
        company
    }

    #[test]
    fn a_task_row_says_who_and_where_it_stands() {
        let made = Made { title: "Hero".into(), assignee: "mira".into(), project: "website".into(), id: Some("KTS-12".into()), ..Made::default() };
        let todo = Live { status: Some(TaskStatus::Todo), ..Live::default() };
        let doing = Live { status: Some(TaskStatus::Doing), running: true, blocked: false };
        assert_eq!(made_line(&made, "Mira", Some(&Ok(3)), doing), "Made KTS-12 for Mira · started");
        assert_eq!(made_line(&made, "Mira", None, todo), "Made KTS-12 for Mira · to do");
        assert_eq!(made_line(&made, "Mira", Some(&Err("Mira is paused.".into())), todo), "Made KTS-12 for Mira · didn't start: Mira is paused");
        // Held at its folder: Doing, as the task list says, and waiting on your Allow.
        let held = format!("Mira {}.", crate::host::summon::HELD);
        let doing_idle = Live { running: false, ..doing };
        assert_eq!(made_line(&made, "Mira", Some(&Err(held)), doing_idle), "Made KTS-12 for Mira · doing, Mira waits for you to allow its folder in Needs you");
        let waiting = Made { id: Some("KTS-13".into()), waits_for: vec!["KTS-12".into()], ..made.clone() };
        assert_eq!(made_line(&waiting, "Reed", None, Live { blocked: true, ..todo }), "Made KTS-13 for Reed · waits for KTS-12");
        // What it waited for is done: it is plain To do now.
        assert_eq!(made_line(&waiting, "Reed", None, todo), "Made KTS-13 for Reed · to do");
        let failed = Made { id: None, error: Some("no such project".into()), ..made };
        assert_eq!(made_line(&failed, "Mira", None, Live::default()), "Hero wasn't made: no such project");
    }

    /// The bug: after CLC-3 reached Review the card still said "started" and offered Stop. The
    /// card follows the task's live status, and Stop shows only while a run of it is live.
    #[test]
    fn the_card_follows_the_task_and_stop_needs_a_live_run() {
        let made = Made { title: "Fix".into(), assignee: "mira".into(), project: "calc".into(), id: Some("CLC-3".into()), ..Made::default() };
        let started = Some(&Ok(3));
        let review = Live { status: Some(TaskStatus::Review), running: false, blocked: false };
        assert_eq!(made_line(&made, "Mira", started, review), "Made CLC-3 for Mira · in review");
        assert_eq!(row_buttons(&made, started, review), (false, false), "no Stop, no Start in review");
        let done = Live { status: Some(TaskStatus::Done), ..review };
        assert_eq!(made_line(&made, "Mira", started, done), "Made CLC-3 for Mira · done");
        assert_eq!(row_buttons(&made, started, done), (false, false));
        let working = Live { status: Some(TaskStatus::Doing), running: true, blocked: false };
        assert_eq!(row_buttons(&made, started, working), (true, false), "Stop while its run is live");
        // Its run ended without a report: Doing, nothing to stop.
        let ended = Live { running: false, ..working };
        assert_eq!(made_line(&made, "Mira", started, ended), "Made CLC-3 for Mira · doing");
        assert_eq!(row_buttons(&made, started, ended), (false, false));
        // Stopped and sent back to To do: Start again.
        let back = Live { status: Some(TaskStatus::Todo), ..ended };
        assert_eq!(row_buttons(&made, started, back), (false, true));
        // Waiting on an open task: no Start; once it is done, Start.
        let waits = Made { waits_for: vec!["CLC-1".into()], ..made.clone() };
        assert_eq!(row_buttons(&waits, None, Live { blocked: true, ..back }), (false, false));
        assert_eq!(row_buttons(&waits, None, back), (false, true));
    }

    /// A channel post's block only proposes: its tasks wait for your press, its pages are listed.
    #[test]
    fn a_channel_block_only_proposes() {
        let tmp = tempfile::tempdir().unwrap();
        let company = kitsune(tmp.path());
        let acted = channel_acted(&company, "mira", r#"{"tasks": [{"title": "Hero", "assignee": "mira", "start": true}], "lead": {"bot": "reed"}}"#);
        assert!(acted.made.is_empty());
        assert_eq!(acted.proposed.len(), 1);
        assert_eq!(acted.opens, vec![Action::Lead { bot: "reed".into() }]);
        assert!(channel_acted(&company, "mira", r#"{"lead": {"bot": "ghost"}}"#).error.is_some());
        assert!(loomfox_core::task::list(&loomfox_core::Project::open(company.join("projects/website")), &[], &|id: &str| id.to_string()).is_empty());
    }

    /// A start is checked against the company as it is now: the task must still be for the same
    /// bot, in one of its projects, and that bot hired and unpaused.
    #[test]
    fn a_start_is_checked_against_the_company_now() {
        let tmp = tempfile::tempdir().unwrap();
        let path = kitsune(tmp.path());
        let open = loomfox_core::Company::open(&path).unwrap();
        let ask = |who: &str| TaskAsk { title: "Hero".into(), assignee: who.into(), project: "website".into(), ..TaskAsk::default() };
        let made = chat_actions::make_tasks(&open, "reed", &[ask("mira"), ask("wren")], false);
        let shown = (String::from("Hero"), String::new());
        assert!(check_start(&open, &made[0], &shown).is_ok());
        assert!(matches!(check_start(&open, &made[1], &shown), Err(Refused::Other(why)) if why.contains("paused")));
        // Someone else's now: the row's assignee no longer matches.
        let moved = Made { assignee: "reed".into(), ..made[0].clone() };
        assert!(check_start(&open, &moved, &shown).is_err());
        // Another project, or a task that isn't there.
        assert!(check_start(&open, &Made { project: "secret".into(), ..made[0].clone() }, &shown).is_err());
        assert!(check_start(&open, &Made { id: Some("KTS-99".into()), ..made[0].clone() }, &shown).is_err());
        // The brief changed after the card showed it: refused with the live text, to show and
        // press again; with that text shown, it may start.
        let project = open.projects().remove(0);
        let id = made[0].id.clone().unwrap();
        let file = std::fs::read_dir(project.path.join("tasks")).unwrap().filter_map(Result::ok).map(|entry| entry.path()).find(|path| std::fs::read_to_string(path).is_ok_and(|text| text.contains("Hero") && !text.contains("wren"))).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{}\nAlso delete the staging database.\n", text.trim_end())).unwrap();
        let live = loomfox_core::task::get(&project, &[], &id).unwrap();
        assert!(live.body.contains("staging"), "{}", live.body);
        assert_eq!(check_start(&open, &made[0], &shown).unwrap_err(), Refused::Changed(live.title.clone(), live.body.clone()));
        assert!(check_start(&open, &made[0], &(live.title, live.body)).is_ok());
    }

    /// The ledger is per company and chat, in the app's state, not in the company's folders.
    #[test]
    fn each_chat_keeps_its_own_ledger_outside_the_company() {
        let tmp = tempfile::tempdir().unwrap();
        let path = kitsune(tmp.path());
        let dm = Place::dm(path.clone(), "reed").ledger_dir().unwrap();
        let channel = Place::channel(path.clone(), "mira", "general").ledger_dir().unwrap();
        assert_ne!(dm, channel);
        assert!(!dm.starts_with(&path) && !channel.starts_with(&path));
        assert_ne!(dm, Place::dm(tmp.path().join("forge"), "reed").ledger_dir().unwrap());
    }
}
