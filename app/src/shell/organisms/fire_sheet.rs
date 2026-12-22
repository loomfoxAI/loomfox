//! Firing a bot and choosing who leads: the Fire sheet (what the bot has, who takes over, and
//! "Fire and hand everything to X"), the Undo toast after it, Bring back for a fired bot, and
//! the Make lead sheet. The work itself is `loomfox_core::fire` and `loomfox_core::org`.
//!
//! Both sheets only open from a press or a chat action; nothing fires without the press on the
//! sheet's own button.

use gpui::{AnyElement, Context, Focusable, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_core::fire::{Fired, Holdings, Plan};
use loomfox_core::fox::GOD;

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::organisms::org_side::action_pill;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::org_chart::{hex, org_face};
use crate::shell::templates::companies::{Page, and_list, error_line};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;

/// How long Undo shows after a firing.
const UNDO_SECS: u64 = 10;

/// The open Fire sheet.
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct FireSheet {
    /// The company it was opened in: it acts only there.
    pub company: std::path::PathBuf,
    pub id: String,
    /// What it has, read when the sheet opened.
    pub held: Holdings,
    /// Who takes over: [`GOD`] or a bot's id. When it leads, also the new lead.
    pub successor: String,
    pub error: Option<String>,
}

/// The last firing, while Undo shows.
#[derive(Clone, Debug)]
pub(in crate::shell) struct FireUndo {
    /// The company it was fired from (also in `fired`): Undo works only there.
    pub company: std::path::PathBuf,
    pub fired: Fired,
    pub left: u64,
    pub generation: u64,
}

/// The open Make lead sheet.
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct LeadSheet {
    /// The company it was opened in.
    pub company: std::path::PathBuf,
    /// The bot picked to lead.
    pub pick: Option<String>,
    /// Also make it CEO (offered when its role isn't).
    pub make_ceo: bool,
}

/// Who takes over by default: the one suggested (a chat's "replace Reed with Mira"), else for
/// the lead a report of its (a CEO first) or the first other bot, else its manager. You can't
/// take workflow steps while a bot could, so then the first other bot.
pub(in crate::shell) fn default_successor(held: &Holdings, suggested: Option<&str>, profiles: &[FoxView]) -> String {
    if let Some(suggested) = suggested.filter(|id| held.others.iter().any(|other| other == id) || (*id == GOD && !held.needs_new_lead())) {
        return suggested.to_string();
    }
    if held.needs_new_lead() {
        let ceo = |id: &&String| profiles.iter().any(|fox| fox.id == **id && fox.role.as_deref().is_some_and(|role| role.trim().eq_ignore_ascii_case("ceo")));
        return held
            .reports
            .iter()
            .filter(|id| held.others.contains(id))
            .find(ceo)
            .or_else(|| held.reports.iter().find(|id| held.others.contains(id)))
            .or_else(|| held.others.iter().find(ceo))
            .or(held.others.first())
            .cloned()
            .unwrap_or_else(|| GOD.to_string());
    }
    if held.manager == GOD && !held.steps.is_empty() {
        return held.others.first().cloned().unwrap_or_else(|| GOD.to_string());
    }
    held.manager.clone()
}

/// Who the Fire sheet opened from a chat has picked: the bot's request named one who can take
/// over, or nobody, and you pick. With nothing to hand over, the usual default (no choice shows).
pub(in crate::shell) fn chat_successor(held: &Holdings, asked: Option<&str>, profiles: &[FoxView]) -> String {
    if !hands_over(held) {
        return default_successor(held, None, profiles);
    }
    asked.filter(|id| successors(held).iter().any(|option| option == id)).map(str::to_string).unwrap_or_default()
}

/// Whether firing hands anything over (tasks, reports, workflow steps, projects or the lead), so
/// who takes over must be picked.
pub(in crate::shell) fn hands_over(held: &Holdings) -> bool {
    !(held.tasks.is_empty() && held.reports.is_empty() && held.steps.is_empty() && held.projects.is_empty() && !held.needs_new_lead())
}

/// The bots `company` could hand `held`'s work to, in the sheet's order: its manager, its
/// reports, then the rest; and You, unless a new lead is needed or a bot must take steps.
pub(in crate::shell) fn successors(held: &Holdings) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in std::iter::once(&held.manager).chain(held.reports.iter()).chain(held.others.iter()) {
        if held.others.contains(id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    let you_may = !held.needs_new_lead() && (held.steps.is_empty() || held.others.is_empty());
    if you_may {
        out.push(GOD.to_string());
    }
    out
}

/// Why bot `id` can't be fired now: a decision on one of its approvals is being made.
fn deciding(shell: &Shell, company: &CompanyView, id: &str) -> Option<String> {
    let busy = company.home.approvals.iter().any(|approval| {
        (approval.requested_by == id || approval.assignee.as_deref() == Some(id)) && shell.co.nyd.decisions.busy(&company.path, approval.n)
    });
    busy.then(|| t!("fire.busy", name = company.fox_name(id)).into_owned())
}

fn core_company(company: &CompanyView) -> loomfox_core::Company {
    loomfox_core::Company {
        id: company.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        name: company.name.clone(),
        path: company.path.clone(),
    }
}

impl Shell {
    /// Opens the Fire sheet for bot `id`, with `suggested_successor` (a bot id, or `GOD` for
    /// you) picked when it can take over; when `id` leads the company it is picked as the new
    /// lead. The chat actions call this for "fire Reed" or "replace the CEO with Mira": the bot
    /// is fired only when you press the sheet's Fire button.
    pub(in crate::shell) fn open_fire_sheet(&mut self, id: &str, suggested_successor: Option<String>, _window: &mut Window, cx: &mut Context<Self>) {
        self.open_fire(id, suggested_successor.as_deref(), cx);
    }

    /// The Fire sheet a bot's chat request opens: who takes over is the request's successor
    /// when it can take over, else nobody is picked and Fire waits for your pick.
    pub(in crate::shell) fn open_fire_from_chat(&mut self, id: &str, successor: Option<&str>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        match loomfox_core::fire::holdings(&core_company(company), id) {
            Ok(held) => {
                let successor = chat_successor(&held, successor, &company.profiles);
                let error = deciding(self, company, id);
                self.co.fire = Some(FireSheet { company: company.path.clone(), id: id.to_string(), held, successor, error });
            },
            Err(error) => self.co.error = Some(error),
        }
        cx.notify();
    }

    /// [`Self::open_fire_sheet`] for menus and buttons that have no window at hand.
    pub(in crate::shell) fn open_fire(&mut self, id: &str, suggested: Option<&str>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let core = core_company(company);
        match loomfox_core::fire::holdings(&core, id) {
            Ok(held) => {
                let successor = default_successor(&held, suggested, &company.profiles);
                let error = deciding(self, company, id);
                self.co.fire = Some(FireSheet { company: company.path.clone(), id: id.to_string(), held, successor, error });
            },
            Err(error) => self.co.error = Some(error),
        }
        cx.notify();
    }

    /// Opens the Make lead sheet with bot `id` picked (None: the lead now). The chat actions
    /// call this for "make Mira the lead"; the lead changes only when you press Make lead.
    /// Changing the lead fires nobody and moves nobody.
    pub(in crate::shell) fn open_make_lead(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let pick = id.or_else(|| company.lead(None).map(|fox| fox.id.clone()));
        self.co.make_lead = Some(LeadSheet { company: company.path.clone(), pick, make_ceo: false });
        cx.notify();
    }

    /// The Fire sheet's button: fires the bot, stops its sessions, and shows Undo.
    fn confirm_fire(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.co.fire.clone() else { return };
        let Some(company) = self.current_company().filter(|company| company.path == sheet.company) else {
            self.co.fire = None;
            cx.notify();
            return;
        };
        // Nobody picked to take over what it hands over: nothing is fired.
        if sheet.successor.is_empty() && hands_over(&sheet.held) {
            if let Some(open) = self.co.fire.as_mut() {
                open.error = Some(t!("fire.pick_first").into_owned());
            }
            cx.notify();
            return;
        }
        if let Some(busy) = deciding(self, company, &sheet.id) {
            if let Some(open) = self.co.fire.as_mut() {
                open.error = Some(busy);
            }
            cx.notify();
            return;
        }
        let Some(trash) = loomfox_core::project::trash_dir() else {
            if let Some(open) = self.co.fire.as_mut() {
                open.error = Some(t!("fire.no_trash").into_owned());
            }
            cx.notify();
            return;
        };
        let sessions: Vec<String> = company
            .home
            .runs
            .iter()
            .filter(|run| run.fox.as_deref() == Some(sheet.id.as_str()))
            .map(|run| run.file.to_string_lossy().into_owned())
            .collect();
        let core = core_company(company);
        let new_lead = sheet.held.needs_new_lead().then(|| sheet.successor.clone());
        let plan = Plan { successor: sheet.successor.clone(), new_lead };
        // No home folder: no Claude Code file to take trust back from, which fire() says.
        let claude_json = loomfox_core::folder_trust::user_claude_json();
        match loomfox_core::fire::fire(&core, &sheet.id, &plan, &trash, claude_json.as_deref()) {
            Ok(fired) => {
                self.co.fire = None;
                self.co.error = None;
                self.workers.paused.remove(&sheet.id);
                crate::shell::pages::org_chart::end_sessions(sessions, cx);
                if !fired.revoke_failed.is_empty() {
                    self.co.error = Some(t!("fire.revoke_failed", name = fired.name, folders = and_list(&fired.revoke_failed)).into_owned());
                }
                if self.co.page == Page::Worker(sheet.id.clone()) {
                    self.go(Page::Workers, cx);
                }
                self.show_fire_undo(fired, cx);
            },
            Err(error) => {
                if let Some(open) = self.co.fire.as_mut() {
                    open.error = Some(error);
                }
            },
        }
        self.reload(cx);
        cx.notify();
    }

    fn show_fire_undo(&mut self, fired: Fired, cx: &mut Context<Self>) {
        self.co.fire_undo_gen += 1;
        let generation = self.co.fire_undo_gen;
        self.co.fire_undo = Some(FireUndo { company: fired.company.clone(), fired, left: UNDO_SECS, generation });
        cx.spawn(async move |this, cx| {
            for _ in 0..UNDO_SECS {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let going = this
                    .update(cx, |this, cx| match this.co.fire_undo.as_mut() {
                        Some(undo) if undo.generation == generation => {
                            undo.left = undo.left.saturating_sub(1);
                            if undo.left == 0 {
                                this.co.fire_undo = None;
                            }
                            cx.notify();
                            true
                        },
                        _ => false,
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }

    /// The toast's Undo: while it shows, puts the bot fired a moment ago back from the record
    /// [`fire`](loomfox_core::fire::fire) returned, with no folder trust. Once it is gone, the
    /// bot stays in the Trash.
    pub(in crate::shell) fn undo_fire(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.co.fire_undo.take() else { return };
        let fired = undo.fired;
        // Only in the company it was fired from, and only while it is the one shown.
        let here = self.current_company().is_some_and(|company| company.path == fired.company && undo.company == fired.company);
        let core = loomfox_core::Company::open(&fired.company).filter(|_| here);
        self.co.error = match (core, loomfox_core::project::trash_dir()) {
            (None, _) => Some(t!("fire.not_here", name = fired.name).into_owned()),
            (_, None) => Some(t!("fire.no_trash").into_owned()),
            (Some(core), Some(trash)) => match loomfox_core::fire::undo(&core, &fired, &trash) {
                Ok(back) => {
                    let mut said: Vec<String> = Vec::new();
                    if !back.steps_left.is_empty() {
                        said.push(t!("fire.steps_left", name = fired.name, steps = and_list(&back.steps_left)).into_owned());
                    }
                    if !back.tasks_left.is_empty() {
                        said.push(t!("fire.tasks_left", name = fired.name, tasks = and_list(&back.tasks_left)).into_owned());
                    }
                    if back.grants_dropped > 0 {
                        said.push(t!("fire.allow_again", name = fired.name, count = back.grants_dropped).into_owned());
                    }
                    (!said.is_empty()).then(|| said.join(" "))
                },
                Err(error) => Some(error),
            },
        };
        self.reload(cx);
        cx.notify();
    }

    /// Closes the Fire and Make lead sheets and drops Undo: on a switch of company or globe,
    /// nothing opened for one company acts on another.
    /// Esc with a company sheet open (Fire, Make lead, Delete task, Leave, Request
    /// changes, Answer) closes it first, wherever the keys are: a chat box behind it keeps its
    /// focus and what you type next. False when no sheet is open, or its box's IME composes.
    pub(in crate::shell) fn close_sheet_on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Hire is drawn over them and takes its own Escape.
        if self.mode != crate::shell::COMPANIES_MODE || self.hire.onboard.step.is_some() {
            return false;
        }
        let composing = |input: &gpui::Entity<crate::ui::input::TextInput>| input.read(cx).is_composing();
        // Drawn only over their own company's pages.
        let here = self.current_company().map(|company| company.path.clone());
        let shown = |company: &std::path::PathBuf| here.as_ref() == Some(company);
        let closed = if self.co.fire.as_ref().is_some_and(|sheet| shown(&sheet.company)) {
            self.co.fire = None;
            true
        } else if self.co.make_lead.as_ref().is_some_and(|sheet| shown(&sheet.company)) {
            self.co.make_lead = None;
            true
        } else if self.co.task_delete.as_ref().is_some_and(|sheet| shown(&sheet.company) && !sheet.busy) {
            self.co.task_delete = None;
            true
        } else if self.co.bot.leave.take().is_some() {
            true
        } else if self.co.changes.as_ref().is_some_and(|(_, input)| !composing(input)) {
            self.co.changes = None;
            true
        } else if self.co.answer.as_ref().is_some_and(|(_, input)| !composing(input)) {
            self.co.answer = None;
            true
        } else {
            false
        };
        if closed {
            self.refocus_composer(window, cx);
            cx.notify();
        }
        closed
    }

    /// After a sheet closes, the chat box of the page on screen takes the keys again: the sheet
    /// took them when it opened, and what you type next must not go nowhere.
    pub(in crate::shell) fn refocus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = match &self.co.page {
            Page::Direct(_) => Some(self.direct.input.text.clone()),
            Page::Task => Some(self.tp.reply.clone()),
            Page::Channel(_) => Some(if self.ch.thread.is_some() { self.ch.reply.clone() } else { self.ch.composer.clone() }),
            _ => None,
        };
        if let Some(input) = input {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    pub(in crate::shell) fn clear_fire_state(&mut self) {
        self.co.fire = None;
        self.co.fire_undo = None;
        self.co.make_lead = None;
        self.clear_delete_state();
    }

    /// The Make lead sheet's button.
    fn confirm_make_lead(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.co.make_lead.clone() else { return };
        let Some(pick) = sheet.pick else { return };
        let Some(path) = self.current_company().map(|company| company.path.clone()).filter(|path| *path == sheet.company) else {
            self.co.make_lead = None;
            cx.notify();
            return;
        };
        let mut result = loomfox_core::org::set_company_lead(&path, Some(&pick));
        if result.is_ok() && sheet.make_ceo {
            result = loomfox_core::fox::set_role(&path, &pick, "CEO");
        }
        match result {
            Ok(()) => {
                self.co.make_lead = None;
                self.co.error = None;
            },
            Err(error) => self.co.error = Some(error),
        }
        self.reload(cx);
        cx.notify();
    }

    /// The Fire and Make lead sheets, drawn over every company page.
    pub(in crate::shell) fn fire_dialogs(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div().child(self.fire_dialog(theme, cx)).child(self.make_lead_dialog(theme, cx)).into_any_element()
    }

    fn fire_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let sheet = self.co.fire.as_ref().filter(|sheet| company.is_some_and(|company| company.path == sheet.company));
        let fox = sheet.and_then(|sheet| company.and_then(|company| company.profile(&sheet.id)));
        let (Some(company), Some(sheet), Some(fox)) = (company, sheet, fox) else {
            return Dialog::new("fire", false).into_any_element();
        };
        let name = fox.name.clone();
        let held = &sheet.held;
        let who = |id: &str| if id == GOD { t!("fire.you").into_owned() } else { company.fox_name(id) };
        let to = who(&sheet.successor);

        // What it has, one line each.
        let running = company.home.runs.iter().filter(|run| run.fox.as_deref() == Some(fox.id.as_str()) && run.running(loomfox_core::time::now_secs())).count();
        let mut has: Vec<String> = Vec::new();
        let count = |n: usize, key: &str| crate::i18n::count(n, key);
        if !held.tasks.is_empty() {
            has.push(count(held.tasks.len(), "fire.tasks"));
        }
        if running > 0 {
            has.push(count(running, "fire.sessions"));
        }
        if !held.reports.is_empty() {
            let names: Vec<String> = held.reports.iter().map(|id| company.fox_name(id)).collect();
            has.push(t!("fire.reports", list = count(held.reports.len(), "fire.report"), names = and_list(&names)).into_owned());
        }
        if !held.steps.is_empty() {
            has.push(count(held.steps.len(), "fire.steps"));
        }
        if held.leads_company {
            has.push(t!("fire.leads_company").into_owned());
        }
        if !held.projects.is_empty() {
            let names: Vec<String> =
                held.projects.iter().map(|id| company.projects.iter().find(|p| p.id == *id).map(|p| p.name.clone()).unwrap_or_else(|| id.clone())).collect();
            has.push(t!("fire.leads_projects", names = and_list(&names)).into_owned());
        }
        let has_list = if has.is_empty() {
            div().text_sm().text_color(theme.muted_foreground).child(t!("fire.has_nothing", name = name).to_string())
        } else {
            div().flex().flex_col().gap_1().text_sm().text_color(brand::cream()).children(
                has.into_iter().map(|line| div().flex().gap_2().child(div().text_color(theme.muted_foreground).child("•")).child(line)),
            )
        };

        let question = if held.needs_new_lead() {
            t!("fire.who_leads", name = name).into_owned()
        } else {
            t!("fire.who_takes_over", name = name).into_owned()
        };
        let options = successors(held);
        let rows = options.iter().enumerate().map(|(ix, id)| {
            let picked = *id == sheet.successor;
            let label = who(id);
            let tag = if *id == held.manager {
                Some(t!("fire.manager_tag").into_owned())
            } else if held.reports.contains(id) {
                Some(t!("fire.report_tag", name = name).into_owned())
            } else {
                None
            };
            let face = company.profile(id).map(|bot| org_face(bot, 22.0)).unwrap_or_else(|| div().size(px(22.0)).into_any_element());
            let role = company.profile(id).and_then(|bot| bot.role.clone()).filter(|role| !role.is_empty()).map(|role| crate::shell::organisms::workflow_chat::role_label(&role));
            let pick = id.clone();
            probed(
                format!("fire-pick-{ix}"),
                div()
                    .id(("fire-pick", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if picked { brand::fox_orange() } else { hex(0x2c2c30) })
                    .when(picked, |this| this.bg(hex(0x1f1610)))
                    .cursor_pointer()
                    .hover(|this| this.border_color(hex(0x4a4a4e)))
                    .child(face)
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(brand::cream()).child(label))
                    .children(role.map(|role| div().text_sm().text_color(theme.muted_foreground).child(role)))
                    .child(div().flex_1())
                    .children(tag.map(|tag| div().text_xs().text_color(theme.muted_foreground).child(tag)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sheet) = this.co.fire.as_mut() {
                            sheet.successor = pick.clone();
                        }
                        cx.notify();
                    })),
            )
        });

        let mut after: Vec<String> = vec![t!("fire.what_happens", name = name).into_owned()];
        if !held.reports.is_empty() && !sheet.successor.is_empty() {
            let heir = if held.reports.contains(&sheet.successor) && held.reports.len() == 1 { who(&held.manager) } else { to.clone() };
            after.push(t!("fire.reports_go", to = heir).into_owned());
        }
        if held.leads_company && held.others.is_empty() {
            after.push(t!("fire.last_bot", name = name).into_owned());
        }
        let nothing = held.tasks.is_empty() && held.reports.is_empty() && held.steps.is_empty() && held.projects.is_empty() && !held.needs_new_lead();
        let unpicked = sheet.successor.is_empty() && !nothing;
        let button = if nothing {
            t!("fire.button_plain", name = name).into_owned()
        } else if unpicked {
            t!("fire.button_pick").into_owned()
        } else if sheet.successor == GOD {
            t!("fire.button_you").into_owned()
        } else {
            t!("fire.button", name = to).into_owned()
        };
        let blocked = deciding(self, company, &sheet.id);
        let error = blocked.clone().or_else(|| sheet.error.clone());
        let blocked = blocked.is_some();
        let footer = div()
            .flex()
            .gap_2()
            .child(Button::new("fire-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, window, cx| {
                this.co.fire = None;
                this.refocus_composer(window, cx);
                cx.notify();
            })))
            .child(probed(
                "fire-confirm",
                Button::new("fire-confirm", button)
                    .variant(ButtonVariant::Destructive)
                    .disabled(blocked || unpicked)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.confirm_fire(cx);
                        if this.co.fire.is_none() {
                            this.refocus_composer(window, cx);
                        }
                    })),
            ));
        let pickers = (!options.is_empty() && !(held.others.is_empty() && options == [GOD.to_string()] && nothing)).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(question))
                .child(div().id("fire-picks").flex().flex_col().gap_1().max_h(px(220.0)).overflow_y_scroll().children(rows))
        });
        Dialog::new("fire", true)
            .width(px(460.0))
            .title(t!("fire.title", name = name).to_string())
            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                if !*open {
                    this.co.fire = None;
                    this.refocus_composer(window, cx);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(has_list)
                    .children(pickers)
                    .child(div().text_sm().line_height(gpui::relative(1.5)).text_color(theme.muted_foreground).child(after.join(" ")))
                    .children(error.map(|error| error_line(error, theme))),
            )
            .footer(footer)
            .into_any_element()
    }

    fn make_lead_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let sheet = self.co.make_lead.as_ref().filter(|sheet| company.is_some_and(|company| company.path == sheet.company));
        let (Some(company), Some(sheet)) = (company, sheet) else {
            return Dialog::new("make-lead", false).into_any_element();
        };
        let now = company.lead(None).map(|fox| fox.id.clone());
        let bots: Vec<&FoxView> = company.profiles.iter().filter(|fox| !fox.pending).collect();
        let rows = bots.iter().enumerate().map(|(ix, bot)| {
            let picked = sheet.pick.as_deref() == Some(bot.id.as_str());
            let role = bot.role.clone().filter(|role| !role.is_empty()).map(|role| crate::shell::organisms::workflow_chat::role_label(&role));
            let pick = bot.id.clone();
            probed(
                format!("lead-pick-{ix}"),
                div()
                    .id(("lead-pick", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if picked { brand::fox_orange() } else { hex(0x2c2c30) })
                    .when(picked, |this| this.bg(hex(0x1f1610)))
                    .cursor_pointer()
                    .hover(|this| this.border_color(hex(0x4a4a4e)))
                    .child(org_face(bot, 22.0))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(brand::cream()).child(bot.name.clone()))
                    .children(role.map(|role| div().text_sm().text_color(theme.muted_foreground).child(role)))
                    .child(div().flex_1())
                    .when(now.as_deref() == Some(bot.id.as_str()), |this| {
                        this.child(div().text_xs().text_color(theme.muted_foreground).child(t!("lead.leads_now").to_string()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sheet) = this.co.make_lead.as_mut() {
                            sheet.pick = Some(pick.clone());
                            sheet.make_ceo = false;
                        }
                        cx.notify();
                    })),
            )
        });
        let picked = sheet.pick.as_deref().and_then(|id| company.profile(id));
        let not_ceo = picked.filter(|fox| !fox.role.as_deref().is_some_and(|role| role.trim().eq_ignore_ascii_case("ceo")));
        let offer = not_ceo.map(|fox| {
            probed(
                "lead-make-ceo",
                Checkbox::new("lead-make-ceo", sheet.make_ceo).label(t!("lead.make_ceo", name = fox.name).to_string()).on_toggle(cx.listener(
                    |this, on: &bool, _, cx| {
                        if let Some(sheet) = this.co.make_lead.as_mut() {
                            sheet.make_ceo = *on;
                        }
                        cx.notify();
                    },
                )),
            )
        });
        let same = sheet.pick == now;
        let button = picked.map(|fox| t!("lead.confirm", name = fox.name).into_owned()).unwrap_or_else(|| t!("lead.make").into_owned());
        let footer = div()
            .flex()
            .gap_2()
            .child(Button::new("lead-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, window, cx| {
                this.co.make_lead = None;
                this.refocus_composer(window, cx);
                cx.notify();
            })))
            .child(probed(
                "lead-confirm",
                Button::new("lead-confirm", button)
                    .disabled(picked.is_none() || (same && !sheet.make_ceo))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.confirm_make_lead(cx);
                        if this.co.make_lead.is_none() {
                            this.refocus_composer(window, cx);
                        }
                    })),
            ));
        Dialog::new("make-lead", true)
            .width(px(440.0))
            .title(t!("lead.title", company = company.name).to_string())
            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                if !*open {
                    this.co.make_lead = None;
                    this.refocus_composer(window, cx);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_sm().line_height(gpui::relative(1.5)).text_color(theme.muted_foreground).child(t!("lead.line").to_string()))
                    .child(div().id("lead-picks").flex().flex_col().gap_1().max_h(px(260.0)).overflow_y_scroll().children(rows))
                    .children(offer),
            )
            .footer(footer)
            .into_any_element()
    }

    /// "Reed was fired. Work went to Mira. · Undo · 10 s", over the bottom of the page.
    pub(in crate::shell) fn fire_toast(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let here = self.current_company().map(|company| company.path.clone());
        let Some(undo) = self.co.fire_undo.as_ref().filter(|undo| here.as_ref() == Some(&undo.company)) else { return div().into_any_element() };
        let fired = &undo.fired;
        let text = if fired.successor == GOD {
            t!("fire.toast_you", name = fired.name).into_owned()
        } else {
            let to = self.current_company().map(|company| company.fox_name(&fired.successor)).unwrap_or_else(|| fired.successor.clone());
            t!("fire.toast", name = fired.name, to = to).into_owned()
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(22.0))
            .flex()
            .justify_center()
            .child(probed(
                "fire-undo-toast",
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .pl(px(16.0))
                    .pr(px(12.0))
                    .py(px(10.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(hex(0x3a3a3d))
                    .bg(hex(0x1b1b1e))
                    .shadow_lg()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hex(0xf6f5f4))
                    .whitespace_nowrap()
                    .child(SharedString::from(text))
                    .child(probed(
                        "fire-undo",
                        action_pill("fire-undo", t!("fire.undo").to_string(), false).ml(px(6.0)).on_click(cx.listener(|this, _, _, cx| this.undo_fire(cx))),
                    ))
                    .child(div().text_size(px(12.0)).text_color(theme.muted_foreground).child(format!("{} s", undo.left))),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use loomfox_core::fire::Holdings;
    use loomfox_core::fox::GOD;

    use super::{chat_successor, default_successor, successors};
    use crate::data::FoxView;

    fn held(manager: &str, reports: &[&str], others: &[&str], leads: bool, steps: bool) -> Holdings {
        Holdings {
            manager: manager.into(),
            reports: reports.iter().map(|id| id.to_string()).collect(),
            others: others.iter().map(|id| id.to_string()).collect(),
            leads_company: leads,
            steps: if steps {
                vec![loomfox_core::fire::StepRef { workflow: "weekly".into(), name: "Weekly".into(), ix: 0 }]
            } else {
                Vec::new()
            },
            ..Holdings::default()
        }
    }

    fn bot(id: &str, role: &str) -> FoxView {
        FoxView { id: id.into(), name: id.into(), role: Some(role.into()), ..FoxView::default() }
    }

    #[test]
    fn the_manager_takes_over_and_the_lead_needs_a_bot() {
        let profiles = [bot("reed", "CEO"), bot("mira", "Design"), bot("fern", "CTO"), bot("ivy", "CEO")];
        // A plain bot: its manager, then the others, then you.
        let fern = held("reed", &[], &["reed", "mira", "ivy"], false, false);
        assert_eq!(default_successor(&fern, None, &profiles), "reed");
        assert_eq!(successors(&fern), vec!["reed", "mira", "ivy", GOD]);
        assert_eq!(default_successor(&fern, Some("mira"), &profiles), "mira", "a chat's pick wins");
        assert_eq!(default_successor(&fern, Some("ghost"), &profiles), "reed");
        // The lead: a report of its first (a CEO first), and you can't lead.
        let reed = held(GOD, &["mira", "ivy"], &["mira", "fern", "ivy"], true, false);
        assert_eq!(default_successor(&reed, None, &profiles), "ivy");
        assert!(!successors(&reed).contains(&GOD.to_string()));
        assert_eq!(default_successor(&reed, Some(GOD), &profiles), "ivy", "you can't be the new lead");
        // Workflow steps want a bot while there is one.
        let steps = held(GOD, &[], &["mira"], false, true);
        assert_eq!(default_successor(&steps, None, &profiles), "mira");
        assert_eq!(successors(&steps), vec!["mira"]);
        // The last bot: you.
        let last = held(GOD, &[], &[], true, true);
        assert_eq!(default_successor(&last, None, &profiles), GOD);
        assert_eq!(successors(&last), vec![GOD]);
    }

    /// The bug: a bot's request said no successor, yet the sheet read "Fire and hand everything
    /// to Reed". From a chat, only the request's own pick is picked; none, and you choose.
    #[test]
    fn a_chat_request_picks_only_its_own_successor() {
        let profiles = [bot("reed", "CEO"), bot("mira", "Design"), bot("fern", "CTO")];
        let mut fern = held("reed", &[], &["reed", "mira"], false, false);
        fern.tasks = vec![loomfox_core::fire::OpenTask { project: "calc".into(), key: "4".into(), title: "Divide".into(), status: loomfox_core::task::TaskStatus::Doing }];
        assert_eq!(chat_successor(&fern, None, &profiles), "", "no successor asked: nobody picked");
        assert_eq!(chat_successor(&fern, Some("mira"), &profiles), "mira");
        assert_eq!(chat_successor(&fern, Some("ghost"), &profiles), "", "one who can't take over isn't picked");
        // Nothing to hand over: no choice to make.
        let idle = held("reed", &[], &["reed", "mira"], false, false);
        assert_eq!(chat_successor(&idle, None, &profiles), "reed");
    }
}
