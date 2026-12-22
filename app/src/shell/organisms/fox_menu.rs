//! The fox in the macOS menu bar, from the Shell's side: what its menu shows
//! ([`crate::fox_menu::FoxMenu`], drawn by `status_item`) and what each of its items does.

use gpui::{Context, Window};
use loomfox_core::task::TaskStatus;

use crate::app_menu::{FindCompany, NewGlobe, OpenSettings, PauseAllWorkers};
use crate::data::CompanyView;
use crate::fox_menu::{FoxCommand, FoxGroup, FoxMenu, FoxRow, FoxTarget, clip};
use crate::shell::pages::settings_page::SettingsSection;
use crate::shell::templates::companies::Page;
use crate::shell::{CODE_MODE, COMPANIES_MODE, Shell};

/// How long a row's text may run before it is clipped.
const TITLE_CHARS: usize = 44;
const LINE_CHARS: usize = 52;

impl Shell {
    /// What the fox's menu shows now, across every company of the globe.
    pub(in crate::shell) fn fox_menu(&self, cx: &gpui::App) -> FoxMenu {
        let now = loomfox_core::time::now_secs();
        let today = loomfox_core::time::local(now).date;
        let mut menu = FoxMenu {
            globes: self.globes.iter().map(|globe| globe.name.clone()).collect(),
            globe: self.active_globe_ix().unwrap_or(usize::MAX),
            notify: self.projects.state.notifications.enabled && self.projects.state.notifications.needs_input,
            do_not_disturb: self.projects.state.notifications.do_not_disturb,
            has_company: self.current_company().is_some(),
            badge: self.notice_badge(cx),
            ..FoxMenu::default()
        };
        let mut budget: Option<f64> = None;
        for (ix, company) in self.companies.iter().enumerate() {
            for need in self.all_needs(company, now, cx) {
                let parts = self.need_parts(company, &need, now);
                let line = if parts.line.is_empty() {
                    company.name.clone()
                } else {
                    format!("{} · {}", company.name, parts.line)
                };
                menu.needs.push(FoxRow {
                    target: FoxTarget::Need { company: ix, key: need.key() },
                    title: clip(&parts.title, TITLE_CHARS),
                    line: clip(&line, LINE_CHARS),
                    portrait: parts.portrait,
                });
            }
            let working = working(ix, company, now);
            if !working.is_empty() {
                menu.working.push(FoxGroup { company: company.name.clone(), rows: working });
            }
            menu.today.extend(finished_today(ix, company, &today, self.companies.len() > 1));
            menu.spent_today += company.home.runs_today.values().map(|day| day.usd).sum::<f64>();
            menu.month.0 += company.home.spend;
            if let Some(settings) = &company.home.budget {
                *budget.get_or_insert(0.0) += settings.monthly_usd;
            }
        }
        menu.month.1 = budget;
        menu
    }

    /// Does what the fox's menu item asks. Runs with the window in front.
    pub fn fox_menu_command(&mut self, command: FoxCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            FoxCommand::Open | FoxCommand::Quit => {},
            FoxCommand::Row(FoxTarget::Need { company, key }) => self.open_fox_need(company, &key, window, cx),
            FoxCommand::Row(FoxTarget::Bot { company, fox }) => {
                self.show_company(company, window, cx);
                self.co.worker_tab = crate::shell::pages::bot_page::BotTab::default();
                self.go(Page::Worker(fox), cx);
            },
            // The fox may take you to Companies, as the top bar does; its menu items are greyed
            // out in the other modes, so it calls them itself.
            FoxCommand::Row(FoxTarget::MoreNeeds) => {
                self.show_company(self.company, window, cx);
                self.company_page(Page::Inbox, cx);
            },
            FoxCommand::Globe(ix) => self.switch_globe_at(ix, window, cx),
            FoxCommand::NewGlobe => window.dispatch_action(Box::new(NewGlobe), cx),
            FoxCommand::ManageGlobes => self.open_settings_section(SettingsSection::Globes, window, cx),
            FoxCommand::FindCompany => window.dispatch_action(Box::new(FindCompany), cx),
            FoxCommand::Search => {
                if self.mode == CODE_MODE && self.mode_page_drawn() {
                    self.open_menu(window, cx);
                } else {
                    self.show_companies_page(window, cx);
                    self.open_company_find(window, cx);
                }
            },
            FoxCommand::NewTask => {
                if !self.sheets_drawn() {
                    self.show_companies_page(window, cx);
                }
                self.new_task_here(window, cx);
            },
            FoxCommand::MessageBot => {
                self.set_mode(COMPANIES_MODE, window, cx);
                self.open_message_bot(window, cx);
            },
            FoxCommand::PauseAll => window.dispatch_action(Box::new(PauseAllWorkers), cx),
            FoxCommand::Notify => {
                let on = !(self.projects.state.notifications.enabled && self.projects.state.notifications.needs_input);
                self.change_notifications(cx, |settings| {
                    settings.needs_input = on;
                    if on {
                        settings.enabled = true;
                    }
                });
            },
            FoxCommand::DoNotDisturb => {
                self.change_notifications(cx, |settings| settings.do_not_disturb = !settings.do_not_disturb)
            },
            FoxCommand::Settings => window.dispatch_action(Box::new(OpenSettings), cx),
        }
    }

    /// Companies mode with its page drawn: Settings closes.
    fn show_companies_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(COMPANIES_MODE, window, cx);
        if self.agent_settings.open {
            self.close_settings(cx);
        }
    }

    /// Companies mode, on the company at `ix`.
    fn show_company(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show_companies_page(window, cx);
        if ix < self.companies.len() && ix != self.company {
            self.select_company(ix, window, cx);
        }
    }

    /// Opens the need with this key as its row on Needs you would; Needs you if it has gone.
    fn open_fox_need(&mut self, company: usize, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_company(company, window, cx);
        let now = loomfox_core::time::now_secs();
        let target = self.companies.get(company).and_then(|view| {
            let need = self.all_needs(view, now, cx).into_iter().find(|need| need.key() == key)?;
            let parts = self.need_parts(view, &need, now);
            Some((parts.open, parts.act))
        });
        match target {
            Some((open, act)) => self.open_need(open, act, window, cx),
            None => self.company_page(Page::Inbox, cx),
        }
    }
}

/// The company's bots with a run going, each once: their task and where it stands.
fn working(ix: usize, company: &CompanyView, now: u64) -> Vec<FoxRow> {
    let mut rows: Vec<FoxRow> = Vec::new();
    for run in &company.home.runs {
        let Some(id) = run.fox.as_deref() else { continue };
        if rows.iter().any(|row| matches!(&row.target, FoxTarget::Bot { fox, .. } if fox == id)) {
            continue;
        }
        // A run that stopped is in Needs you already, not at work.
        let face = run.state.face(now);
        if !face.running {
            continue;
        }
        let Some(fox) = company.profile(id) else { continue };
        // A chat's run may have neither a task nor a project: only where it stands.
        let what = run.task.clone().or_else(|| Some(run.project.clone()).filter(|project| !project.is_empty()));
        rows.push(FoxRow {
            target: FoxTarget::Bot { company: ix, fox: id.to_string() },
            title: fox.name.clone(),
            line: clip(&what.into_iter().chain([face.label.to_string()]).collect::<Vec<_>>().join(" · "), LINE_CHARS),
            portrait: fox.portrait.clone(),
        });
    }
    rows
}

/// Each hired bot's last task finished today ("Booking form · 09:40"), or Idle. With more than
/// one company, the line names the bot's.
fn finished_today(ix: usize, company: &CompanyView, today: &str, name_company: bool) -> Vec<FoxRow> {
    company
        .profiles
        .iter()
        .filter(|fox| !fox.pending)
        .map(|fox| {
            let last = company
                .task_rows()
                .filter(|row| row.fox.as_deref() == Some(fox.id.as_str()))
                .filter_map(|row| row.task.as_ref())
                .filter(|task| task.status == TaskStatus::Done)
                .filter_map(|task| {
                    let at = loomfox_core::time::parse_rfc3339(&task.updated)?;
                    let local = loomfox_core::time::local(at);
                    (local.date == today).then_some((at, task.title.clone(), local.hm))
                })
                .max_by_key(|(at, ..)| *at);
            let mut line = match last {
                Some((_, title, hm)) => format!("{title} · {hm}"),
                None => crate::shell::atoms::glyphs::Glyph::Idle.label().to_string(),
            };
            if name_company {
                line = format!("{line} · {}", company.name);
            }
            FoxRow {
                target: FoxTarget::Bot { company: ix, fox: fox.id.clone() },
                title: fox.name.clone(),
                line: clip(&line, LINE_CHARS),
                portrait: fox.portrait.clone(),
            }
        })
        .collect()
}

#[cfg(feature = "screenshot")]
impl Shell {
    /// For the screenshot harness: does what picking the item `id` of the fox's menu does, as
    /// the menu stands now, and says what that item reads. `list` names every item instead.
    pub fn pick_fox_menu_item(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<String, String> {
        let entries = crate::fox_menu::layout(&self.fox_menu(cx));
        if id == "list" {
            return Ok(crate::fox_menu::outline(&entries).join(" | "));
        }
        let command = crate::fox_menu::command(&entries, id).ok_or_else(|| format!("no menu bar item {id}"))?;
        let said = format!("{id}: {command:?}");
        self.fox_menu_command(command, window, cx);
        Ok(said)
    }
}
