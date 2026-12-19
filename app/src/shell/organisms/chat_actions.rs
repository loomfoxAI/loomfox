//! What a bot's chat answer asked for ([`loomfox_core::chat_actions`]), carried out and shown:
//! a card under the answer, one row per task ("Made KTS-12 for Mira · started", "waits for
//! KTS-12") with Open and Stop or Start, Make these tasks for a proposal, and the Hire page, the
//! Fire confirm or Make lead to open. Hire, fire and lead always end with the user's press there.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, FontWeight, Window, div, prelude::*, px};
use loomfox_core::chat_actions::{self, Acted, Action, Ledger, Made, Opens, TaskAsk};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Where an answer was given: a DM with a bot, or a bot's post in a channel.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Place {
    Dm { fox: String },
    Channel { name: String, post: String },
}

impl Place {
    /// The folder the chat's ledger (`acted.jsonl`) is kept in.
    fn ledger_dir(&self, company: &CompanyView) -> Option<PathBuf> {
        match self {
            Place::Dm { fox } => Some(loomfox_core::workflow_chat::dir(&company.path, fox)),
            Place::Channel { name, .. } => company.channels.iter().find(|item| &item.name == name).map(|item| item.dir.clone()),
        }
    }

    fn channel(&self) -> Option<String> {
        match self {
            Place::Channel { name, .. } => Some(name.clone()),
            Place::Dm { .. } => None,
        }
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

/// A task row's line: who it is for, then started, waiting, to start or why not.
pub(in crate::shell) fn made_line(made: &Made, name: &str, start: Option<&Result<u32, String>>) -> String {
    let Some(id) = &made.id else {
        return t!("chat.not_made", title = made.title, why = made.error.clone().unwrap_or_default()).into_owned();
    };
    let state = match start {
        Some(Ok(_)) => t!("chat.started").into_owned(),
        Some(Err(why)) => t!("chat.not_started", why = why.trim_end_matches('.')).into_owned(),
        None if !made.waits_for.is_empty() => t!("chat.waits_for", ids = made.waits_for.join(", ")).into_owned(),
        None => t!("chat.to_do").into_owned(),
    };
    t!("chat.made", id = id, name = name, state = state).into_owned()
}

impl Shell {
    /// After an answer in a DM: starts the tasks you asked to start (through the guarded path)
    /// and opens the page a hire, fire or lead asks for.
    pub(in crate::shell) fn chat_after_answer(&mut self, fox: &str, acted: Option<&Acted>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(acted) = acted else { return };
        let place = Place::Dm { fox: fox.to_string() };
        for made in acted.made.iter().filter(|made| made.to_start) {
            self.chat_start(place.clone(), made.clone(), cx);
        }
        // Only while you are still in the conversation: an answer that lands later waits on its card.
        let shown = matches!(&self.co.page, crate::shell::templates::companies::Page::Direct(open) if open == fox) || self.direct.side.is_some();
        if let Some(opens) = acted.opens.iter().find_map(Action::opens).filter(|_| shown) {
            self.chat_open(opens, window, cx);
        }
    }

    /// Opens what an action asks for: the Hire page filled in, the Fire confirm, Make lead.
    pub(in crate::shell) fn chat_open(&mut self, opens: Opens, window: &mut Window, cx: &mut Context<Self>) {
        match opens {
            Opens::Hire { name, role, reports_to, brief } => {
                self.open_hire(reports_to, window, cx);
                // Straight to the form (Name, Role, Reports to), as filled in from the chat.
                self.hire.onboard.step = None;
                for (input, value) in [(&self.new_fox.name, name), (&self.new_fox.role, role), (&self.hire.brief, brief)] {
                    input.update(cx, |input, cx| input.set_text(value, window, cx));
                }
                cx.notify();
            },
            Opens::Fire { bot, successor } => self.open_fire(&bot, successor.as_deref(), window, cx),
            Opens::Lead { bot } => self.open_lead(&bot, window, cx),
        }
    }

    /// Fire: the bot's page, where Fire and its confirm live.
    fn open_fire(&mut self, bot: &str, _successor: Option<&str>, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_bot_page(bot, cx);
    }

    /// Make lead: the bot's page, where its role and who it reports to are set.
    fn open_lead(&mut self, bot: &str, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_bot_page(bot, cx);
    }

    /// Makes a proposal's tasks (not started; each row then has Start), kept in the ledger.
    fn chat_make(&mut self, place: Place, turn: String, asks: Vec<TaskAsk>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(dir) = place.ledger_dir(company) else { return };
        let path = company.path.clone();
        let job = cx.background_executor().spawn(async move {
            let open = loomfox_core::Company::open(&path).ok_or_else(|| "The company is gone.".to_string())?;
            let made = chat_actions::make_tasks(&open, &asks, false);
            chat_actions::record_made(&dir, &turn, &made)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.chat_done(result.err(), cx);
            });
        })
        .detach();
    }

    /// Starts task `made` through the guarded path ([`loomfox_host::decided::start_task`]), off
    /// the UI thread, and keeps how it went in the ledger.
    pub(in crate::shell) fn chat_start(&mut self, place: Place, made: Made, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let Some(dir) = place.ledger_dir(company) else { return };
        let Some(id) = made.id.clone() else { return };
        let path = company.path.clone();
        let channel = place.channel();
        let job = cx.background_executor().spawn(async move {
            let started = (|| {
                let open = loomfox_core::Company::open(&path).ok_or_else(|| "The company is gone.".to_string())?;
                let project = open.projects().into_iter().find(|project| project.id == made.project).ok_or_else(|| format!("There is no project {}.", made.project))?;
                let task = loomfox_core::task::get(&project, &[], &id)?;
                let work = loomfox_core::decided::Work { project, task, assignee: made.assignee.clone(), by: Some(loomfox_core::fox::GOD.to_string()), channel };
                let globe = loomfox_core::worker::globe_of(&open.path).unwrap_or_default();
                let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
                let host = || crate::host::shared().ok_or_else(|| t!("co.no_host").into_owned());
                crate::host::decided::start_task(host, &claude_json, &open, &work, |worker| crate::host::summon::agent_for(&globe, &open, worker))
            })();
            chat_actions::record_start(&dir, &id, &started)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.chat_done(result.err(), cx));
        })
        .detach();
    }

    /// Stop on a started task: ends its run's session.
    fn chat_stop(&mut self, run: u32, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let Some(host) = crate::host::shared() else {
            self.co.error = Some(t!("co.no_host_stop").into());
            cx.notify();
            return;
        };
        let job = cx.background_executor().spawn(async move {
            let open = loomfox_core::Company::open(&path).ok_or_else(|| "The company is gone.".to_string())?;
            let file = loomfox_core::dispatch::get(&open, run).ok_or_else(|| t!("co.session_ended").into_owned())?.session_file.to_string_lossy().into_owned();
            let sessions = host.list().map_err(|error| error.to_string())?;
            let found: Vec<u64> =
                sessions.iter().filter(|info| info.exited.is_none() && info.meta.get("session").and_then(|v| v.as_str()) == Some(file.as_str())).map(|info| info.id).collect();
            if found.is_empty() {
                return Err(t!("co.session_ended").into_owned());
            }
            for id in found {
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

    /// After a make, start or stop: the ledger read again, and what went wrong shown.
    fn chat_done(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if let Some(path) = self.current_company().map(|company| company.path.clone()) {
            self.direct.ledger = Ledger::read(&loomfox_core::workflow_chat::dir(&path, &self.direct.fox));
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
        for (n, item) in made.iter().enumerate() {
            let start = item.id.as_ref().and_then(|id| ledger.starts.get(id));
            let line = made_line(item, &name_of(&item.assignee), start);
            let mut row = div().flex().items_center().gap_2().child(div().flex_1().min_w_0().text_sm().child(line));
            if let Some(id) = item.id.clone() {
                let project = item.project.clone();
                row = row.child(probed(
                    format!("{key}-open-{n}"),
                    Button::new(gpui::SharedString::from(format!("{key}-open-{n}")), t!("chat.open").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(cx.listener(
                        move |this, _, window, cx| this.open_task_by_ref(&project, &id, window, cx),
                    )),
                ));
                match start {
                    Some(Ok(run)) => {
                        let run = *run;
                        row = row.child(probed(
                            format!("{key}-stop-{n}"),
                            Button::new(gpui::SharedString::from(format!("{key}-stop-{n}")), t!("chat.stop").to_string())
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .on_click(cx.listener(move |this, _, _, cx| this.chat_stop(run, cx))),
                        ));
                    },
                    // Not started (you didn't ask, or it was refused): Start, unless it waits for another.
                    _ if item.waits_for.is_empty() && !(item.to_start && start.is_none()) => {
                        let (place, item) = (place.clone(), item.clone());
                        row = row.child(probed(
                            format!("{key}-start-{n}"),
                            Button::new(gpui::SharedString::from(format!("{key}-start-{n}")), t!("chat.start").to_string())
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .on_click(cx.listener(move |this, _, _, cx| this.chat_start(place.clone(), item.clone(), cx))),
                        ));
                    },
                    _ => {},
                }
            }
            rows.push(row.into_any_element());
        }
        if made.is_empty() && !acted.proposed.is_empty() {
            for ask in &acted.proposed {
                rows.push(div().text_sm().child(t!("chat.proposed", title = ask.title, name = name_of(&ask.assignee)).into_owned()).into_any_element());
            }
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
                            .on_click(cx.listener(move |this, _, window, cx| this.chat_open(opens.clone(), window, cx))),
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

/// The ledger of a channel's actions, in its folder.
pub(in crate::shell) fn channel_ledger(dir: &Path) -> Ledger {
    Ledger::read(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_row_says_who_and_where_it_stands() {
        let made = Made { title: "Hero".into(), assignee: "mira".into(), project: "website".into(), id: Some("KTS-12".into()), ..Made::default() };
        assert_eq!(made_line(&made, "Mira", Some(&Ok(3))), "Made KTS-12 for Mira · started");
        assert_eq!(made_line(&made, "Mira", None), "Made KTS-12 for Mira · to do");
        assert_eq!(made_line(&made, "Mira", Some(&Err("Mira is paused.".into()))), "Made KTS-12 for Mira · didn't start: Mira is paused");
        let waiting = Made { id: Some("KTS-13".into()), waits_for: vec!["KTS-12".into()], ..made.clone() };
        assert_eq!(made_line(&waiting, "Reed", None), "Made KTS-13 for Reed · waits for KTS-12");
        let failed = Made { id: None, error: Some("no such project".into()), ..made };
        assert_eq!(made_line(&failed, "Mira", None), "Hero wasn't made: no such project");
    }

    /// A channel post's block only proposes: its tasks wait for your press, its pages are listed.
    #[test]
    fn a_channel_block_only_proposes() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path().join("kitsune");
        std::fs::create_dir_all(company.join("projects/website")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune\"\n").unwrap();
        std::fs::write(company.join("projects/website/project.toml"), "name = \"website\"\nkind = \"folder\"\n").unwrap();
        for id in ["reed", "mira"] {
            std::fs::create_dir_all(company.join("foxes").join(id)).unwrap();
            std::fs::write(company.join("foxes").join(id).join("fox.toml"), format!("name = \"{id}\"\nreports_to = \"GOD\"\n")).unwrap();
        }
        let acted = channel_acted(&company, "mira", r#"{"tasks": [{"title": "Hero", "assignee": "mira", "start": true}], "lead": {"bot": "reed"}}"#);
        assert!(acted.made.is_empty());
        assert_eq!(acted.proposed.len(), 1);
        assert_eq!(acted.opens, vec![Action::Lead { bot: "reed".into() }]);
        assert!(channel_acted(&company, "mira", r#"{"lead": {"bot": "ghost"}}"#).error.is_some());
        assert!(loomfox_core::task::list(&loomfox_core::Project::open(company.join("projects/website")), &[], &|id: &str| id.to_string()).is_empty());
    }
}
