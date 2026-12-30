//! Editing a bot on its page: the draft every tab writes into, the Save bar under the page,
//! and the question asked when you leave a bot with unsaved changes. Also Profile's editors
//! (portrait, name, role, manager, instructions, agent and model, what it may do, Pause or
//! remove) and the Browser tab.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, Context, Entity, FontWeight, Window, div, img, prelude::*, px};
use loomfox_core::fox::{GOD, Portrait};

use crate::data::{self, CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::foxes::{fox_badge, you_avatar};
use crate::shell::molecules::portraits::{Choice, Picker, SAMPLES};
use crate::shell::pages::hire_onboard::{tint_thumb, tinted_png};
use crate::shell::organisms::worker_settings::{agent_choice, model_typed, models, select_trigger};
use crate::shell::pages::bot_draft::{self, BotDraft, Values};
use crate::shell::pages::bot_page::BotTab;
use crate::shell::pages::onboarding::{chalk_button, probed};
use crate::shell::templates::companies::Page;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::Side;

/// What a portrait write saves: a sample on its tint (made when written, off the UI thread), or
/// the upload's bytes.
pub(in crate::shell) enum PortraitSource {
    Sample { fox: usize, tint: usize },
    Upload(Portrait),
}

impl PortraitSource {
    fn portrait(self) -> Portrait {
        match self {
            Self::Sample { fox, tint } => Portrait { ext: "png".into(), bytes: tinted_png(fox, tint) },
            Self::Upload(portrait) => portrait,
        }
    }
}

/// One portrait to write to a bot's folder.
pub(in crate::shell) struct PortraitJob {
    company: PathBuf,
    fox: String,
    source: PortraitSource,
}

/// The open bot's portrait writes: one at a time, and the newest pick waits behind the running
/// one, so clicking through samples ends on the last one clicked.
#[derive(Default)]
pub(in crate::shell) struct PortraitWrites {
    running: bool,
    next: Option<PortraitJob>,
}

impl PortraitWrites {
    /// The job to start now, or None when one is running (this one then waits, replacing an
    /// older one that was waiting).
    fn submit(&mut self, job: PortraitJob) -> Option<PortraitJob> {
        if self.running {
            self.next = Some(job);
            return None;
        }
        self.running = true;
        Some(job)
    }

    /// A write ended: the one waiting to start next, if any.
    fn finish(&mut self) -> Option<PortraitJob> {
        let next = self.next.take();
        self.running = next.is_some();
        next
    }
}

/// Where you were going when you left a bot with unsaved changes: done once Save or Discard
/// is picked, dropped by Cancel.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Leave {
    /// Another page (another bot, say), opened on this tab.
    Page(Page, BotTab),
    Mode(usize),
    Company(usize),
    Globe(String),
    /// The window's close button: Loomfox hides.
    Hide,
    Quit,
    /// Code mode's full profile sheet, closed.
    Sheet,
}

#[cfg(any(test, feature = "screenshot"))]
/// The tab an old way into a bot's settings opens, by the section it went to on the old
/// Settings page.
pub(in crate::shell) fn settings_tab(section: &str) -> BotTab {
    match section.to_ascii_lowercase().as_str() {
        "skills" | "memory" => BotTab::Memory,
        "connectors" => BotTab::Connectors,
        "budget" => BotTab::Budget,
        "browser" => BotTab::Browser,
        // Identity, Agent, Remove, and the page itself.
        _ => BotTab::Profile,
    }
}

impl Shell {
    /// Opens bot `id`'s page on `tab`, in Companies (asking first if the bot shown has
    /// unsaved changes).
    pub(in crate::shell) fn open_bot(&mut self, id: &str, tab: BotTab, window: &mut Window, cx: &mut Context<Self>) {
        self.workers.menu = None;
        if self.agent_settings.open {
            self.close_settings(cx);
        }
        if self.mode != crate::shell::COMPANIES_MODE {
            self.set_mode(crate::shell::COMPANIES_MODE, window, cx);
        }
        self.co.worker_tab = tab;
        self.go(Page::Worker(id.to_string()), cx);
    }

    /// The text fields the draft reads from.
    fn bot_inputs(&self) -> [&Entity<TextInput>; 7] {
        let ws = &self.ws;
        [&ws.name, &ws.role, &ws.model, &ws.instructions, &ws.soul, &ws.monthly, &ws.per_task]
    }

    /// The draft as the page shows it: its choices, and what the fields hold.
    pub(in crate::shell) fn bot_values(&self, cx: &App) -> Values {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        let mut values = self.co.bot.draft.edit.clone();
        values.name = text(&self.ws.name);
        values.role = text(&self.ws.role);
        values.instructions = text(&self.ws.instructions);
        values.soul = text(&self.ws.soul);
        values.monthly = text(&self.ws.monthly);
        values.per_task = text(&self.ws.per_task);
        // On Ollama the model is a tag, typed in, whatever the agent's own list.
        if values.runs_on == loomfox_core::ollama::RunsOn::Ollama || model_typed(self.agents.spec(&self.agents.worker_agent(&values.agent))) {
            values.model = text(&self.ws.model);
        }
        values
    }

    /// The open bot has changes not saved yet. While a field is composing (Korean, Japanese…)
    /// this stays what it was, so the bar doesn't come and go under a syllable being built.
    pub(in crate::shell) fn bot_dirty(&self, cx: &App) -> bool {
        if self.co.bot.fox.is_empty() {
            return false;
        }
        if self.bot_inputs().iter().any(|input| input.read(cx).is_composing()) {
            return self.co.bot.was_dirty.get();
        }
        let dirty = self.ws.soul_draft.is_some() || !self.bot_values(cx).same(&self.co.bot.draft.saved);
        self.co.bot.was_dirty.set(dirty);
        dirty
    }

    /// Fills the draft and its fields for bot `id` from its folder.
    pub(in crate::shell) fn load_bot_draft(&mut self, company: &std::path::Path, id: &str, cx: &mut Context<Self>) {
        let saved = Values::read(company, id).unwrap_or_default();
        self.co.bot.draft = BotDraft::new(saved);
        self.co.bot.was_dirty.set(false);
        self.co.bot.portrait_open = false;
        self.ws.picker = Picker::current(self.current_company(), id);
        self.ws.soul_draft = None;
        self.ws.soul_busy = None;
        self.ws.soul_run += 1;
        self.ws.adding = false;
        self.ws.site_adding = false;
        self.ws.sign_adding = false;
        self.fill_bot_inputs(cx);
    }

    /// Puts the draft's text into the fields that don't hold it already.
    fn fill_bot_inputs(&mut self, cx: &mut Context<Self>) {
        let edit = &self.co.bot.draft.edit;
        let fills = [
            (self.ws.name.clone(), edit.name.clone()),
            (self.ws.role.clone(), edit.role.clone()),
            (self.ws.model.clone(), edit.model.clone()),
            (self.ws.instructions.clone(), edit.instructions.clone()),
            (self.ws.soul.clone(), edit.soul.clone()),
            (self.ws.monthly.clone(), edit.monthly.clone()),
            (self.ws.per_task.clone(), edit.per_task.clone()),
        ];
        for (input, text) in fills {
            if input.read(cx).text().as_ref() != text {
                input.update(cx, |input, cx| input.prefill(text, cx));
            }
        }
    }

    /// After something wrote the bot's files (a one-shot action, or a save that stopped
    /// partway): the draft follows what is on disk, keeping its own changes.
    pub(in crate::shell) fn rebase_bot_draft(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let Ok(fresh) = Values::read(&company, &self.co.bot.fox) else { return };
        self.co.bot.draft.edit = self.bot_values(cx);
        self.co.bot.draft.rebase(fresh);
        self.fill_bot_inputs(cx);
    }

    /// Save (or ⌘S): writes every change in the draft; true when all of it was saved.
    pub(in crate::shell) fn save_bot(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return false };
        if self.bot_inputs().iter().any(|input| input.read(cx).is_composing()) {
            return false;
        }
        let id = self.co.bot.fox.clone();
        let edit = self.bot_values(cx);
        let saved = self.co.bot.draft.saved.clone();
        // A bot stopped by its budget resumes through the budget's own path.
        let over = self.bot_over_budget();
        let mut result = bot_draft::apply(&company, &id, &saved, &edit, !over);
        if result.is_ok() && over {
            let monthly = edit.monthly.trim().trim_start_matches('$').parse::<f64>().ok();
            if let Some(usd) = monthly.filter(|_| !Values { monthly: edit.monthly.clone(), ..Values::default() }.same(&Values { monthly: saved.monthly.clone(), ..Values::default() })) {
                self.co.error = None;
                self.raise_and_resume(&id, usd, cx);
            }
            if let Some(on_limit) = edit.on_limit.filter(|on_limit| Some(*on_limit) != saved.on_limit)
                && self.co.error.is_none()
            {
                if on_limit == loomfox_core::usage::OnLimit::KeepGoing {
                    self.change_budget_and_resume(&id, String::new(), cx, move |co, id| loomfox_core::fox::set_on_limit(co, id, on_limit));
                } else if let Err(error) = loomfox_core::fox::set_on_limit(&company, &id, on_limit) {
                    self.co.error = Some(error);
                }
            }
            if let Some(error) = self.co.error.clone() {
                result = Err(error);
            }
        }
        let ok = result.is_ok();
        match result {
            Ok(()) => {
                self.co.error = None;
                self.co.bot.notice = None;
                self.ws.soul_draft = None;
                let fresh = Values::read(&company, &id).unwrap_or_default();
                self.co.bot.draft = BotDraft::new(fresh);
                self.fill_bot_inputs(cx);
                crate::shell::atoms::changes::mark("bot-saved");
            },
            Err(error) => {
                self.co.error = Some(error);
                self.rebase_bot_draft(cx);
            },
        }
        self.co.bot.data.replace(None);
        self.reload(cx);
        cx.notify();
        ok
    }

    /// Discard: the draft and its fields back to what is saved.
    pub(in crate::shell) fn discard_bot(&mut self, cx: &mut Context<Self>) {
        self.co.bot.draft.discard();
        self.ws.soul_draft = None;
        self.ws.soul_busy = None;
        self.ws.soul_run += 1;
        self.co.error = None;
        self.fill_bot_inputs(cx);
        cx.notify();
    }

    /// True when leaving for `leave` has to ask first: the bot page shows, with unsaved
    /// changes, and `leave` goes somewhere else. Opening the same bot on another tab never asks.
    pub(in crate::shell) fn bot_blocks(&mut self, leave: Leave, cx: &mut Context<Self>) -> bool {
        let shown = (self.mode == crate::shell::COMPANIES_MODE
            && !self.agent_settings.open
            && matches!(&self.co.page, Page::Worker(id) if *id == self.co.bot.fox))
            || self.in_bot_sheet();
        if !shown || !self.bot_dirty(cx) {
            return false;
        }
        if let Leave::Page(Page::Worker(id), _) = &leave
            && *id == self.co.bot.fox
        {
            return false;
        }
        self.co.bot.leave = Some(leave);
        cx.notify();
        true
    }

    /// Goes where the bot was being left for.
    fn continue_leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        match leave {
            Leave::Page(page, tab) => {
                self.co.worker_tab = tab;
                self.go(page, cx);
            },
            Leave::Mode(mode) => self.set_mode(mode, window, cx),
            Leave::Company(ix) => self.select_company(ix, window, cx),
            Leave::Globe(account) => {
                let _ = self.switch_globe(&account, window, cx);
            },
            Leave::Hide => cx.hide(),
            Leave::Quit => cx.quit(),
            Leave::Sheet => self.drop_bot_sheet(cx),
        }
    }

    /// Asked by the window's close button: false while the bot page asks about its unsaved
    /// changes first.
    pub fn may_hide(&mut self, cx: &mut Context<Self>) -> bool {
        !self.bot_blocks(Leave::Hide, cx)
    }

    /// ⌘S on the bot page: saves when there is something to save.
    pub(in crate::shell) fn save_bot_key(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = (self.mode == crate::shell::COMPANIES_MODE && !self.agent_settings.open && matches!(self.co.page, Page::Worker(_))) || self.in_bot_sheet();
        if !shown || !self.bot_dirty(cx) {
            return false;
        }
        self.save_bot(cx);
        true
    }

    /// The bar under the bot page: "Unsaved changes · Discard · Save ⌘S" while the draft
    /// differs from what is saved, "Saved" for a moment after a save.
    pub(in crate::shell) fn bot_save_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = |body: AnyElement| {
            div()
                .flex_none()
                .h(px(52.0))
                .px_8()
                .flex()
                .items_center()
                .gap_2()
                .border_t_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .child(body)
                .into_any_element()
        };
        if !self.bot_dirty(cx) {
            let saved = crate::shell::atoms::changes::confirmation(
                "bot-saved",
                div().text_sm().text_color(theme.muted_foreground).child(t!("bot.saved_word").to_string()),
                cx,
            )?;
            return Some(bar(probed("bot-saved", saved)));
        }
        let note = match &self.ws.soul_draft {
            Some(who) => t!("bot.unsaved_soul", who = who).to_string(),
            None => t!("bot.unsaved").to_string(),
        };
        Some(bar(
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().text_sm().child(note))
                .child(probed(
                    "bot-discard",
                    Button::new("bot-discard", t!("bot.discard").to_string())
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, _, cx| this.discard_bot(cx))),
                ))
                .child(probed(
                    "bot-save",
                    chalk_button("bot-save", t!("bot.save_key").to_string(), cx.listener(|this, _, _, cx| {
                        this.save_bot(cx);
                    }))
                    .h(px(28.0)),
                ))
                .into_any_element(),
        ))
    }

    /// Leaving a bot with unsaved changes: Save, Discard or Cancel.
    pub(in crate::shell) fn bot_leave_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.co.bot.leave.is_some();
        let name = self.current_company().and_then(|company| company.profile(&self.co.bot.fox)).map(|fox| fox.name.clone()).unwrap_or_default();
        let footer = div()
            .flex()
            .gap_2()
            .child(probed(
                "bot-leave-cancel",
                Button::new("bot-leave-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, window, cx| {
                    this.co.bot.leave = None;
                    this.refocus_bot_sheet(window, cx);
                    cx.notify();
                })),
            ))
            .child(probed(
                "bot-leave-discard",
                Button::new("bot-leave-discard", t!("bot.discard").to_string()).variant(ButtonVariant::Outline).on_click(cx.listener(|this, _, window, cx| {
                    let Some(leave) = this.co.bot.leave.take() else { return };
                    this.discard_bot(cx);
                    this.continue_leave(leave, window, cx);
                })),
            ))
            .child(probed(
                "bot-leave-save",
                Button::new("bot-leave-save", t!("common.save").to_string()).on_click(cx.listener(|this, _, window, cx| {
                    let Some(leave) = this.co.bot.leave.take() else { return };
                    if this.save_bot(cx) {
                        this.continue_leave(leave, window, cx);
                    }
                })),
            ));
        Dialog::new("bot-leave", open)
            .width(px(420.0))
            .title(t!("bot.leave_title", name = name).to_string())
            .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                if !*open {
                    this.co.bot.leave = None;
                    this.refocus_bot_sheet(window, cx);
                    cx.notify();
                }
            }))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("bot.leave_body").to_string()))
            .footer(footer)
            .into_any_element()
    }

    /// A sample portrait, or an upload, becomes the bot's portrait now: the pick shows at once
    /// and the file is written off the UI thread. Nothing is read again: only this bot's face
    /// is swapped in the loaded data when the write lands.
    fn bot_portrait(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.ws.picker.choice = choice;
        self.ws.picker.error = None;
        let source = match &self.ws.picker.choice {
            Choice::Sample(ix) => PortraitSource::Sample { fox: *ix, tint: self.ws.picker.tint },
            Choice::Upload { portrait, .. } => PortraitSource::Upload(portrait.clone()),
            Choice::Current { .. } => return,
        };
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let job = PortraitJob { company, fox: self.co.bot.fox.clone(), source };
        if let Some(job) = self.co.bot.portrait_writes.submit(job) {
            self.write_portrait(job, cx);
        }
        cx.notify();
    }

    /// Writes one portrait on the background executor; the newest pick waiting behind it
    /// (clicks in a row) is written after, so the last one clicked is the one that stays.
    fn write_portrait(&mut self, job: PortraitJob, cx: &mut Context<Self>) {
        let PortraitJob { company, fox, source } = job;
        let task = {
            let (company, fox) = (company.clone(), fox.clone());
            cx.background_executor().spawn(async move { loomfox_core::fox::set_portrait(&company, &fox, &source.portrait()) })
        };
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.portrait_written(&company, &fox, result, cx);
                if let Some(next) = this.co.bot.portrait_writes.finish() {
                    this.write_portrait(next, cx);
                }
            });
        })
        .detach();
    }

    /// A portrait file landed: that bot's face is read from the file alone and drawn again
    /// wherever it shows (the header, the sidebar, posts); the company is not loaded again.
    fn portrait_written(&mut self, company: &Path, fox: &str, result: Result<PathBuf, String>, cx: &mut Context<Self>) {
        match result {
            Ok(path) => {
                let stamp = data::portrait_stamp(&path);
                let profile = self.companies.iter_mut().find(|each| each.path == company).and_then(|each| each.profiles.iter_mut().find(|profile| profile.id == fox));
                if let Some(profile) = profile {
                    profile.portrait = Some(path.clone());
                    profile.portrait_stamp = stamp;
                }
                // Images are cached by path: a face saved over the same file is read again.
                gpui::ImageSource::from(path).remove_asset(cx);
                if self.co.bot.fox == fox {
                    self.co.error = None;
                    self.co.bot.notice = Some(t!("bot.portrait_saved").into());
                }
            },
            Err(error) => {
                self.co.bot.notice = None;
                self.co.error = Some(error);
            },
        }
        cx.notify();
    }

    /// Generate on an empty soul: one no-tools call (the hire Generate path) from the bot's
    /// name, role and instructions. The draft fills soul.md and waits for Save.
    fn generate_bot_soul(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.bot_values(cx);
        let role = if values.role.trim().is_empty() { "bot".to_string() } else { values.role.trim().to_string() };
        let name = values.name.trim().to_string();
        let prompt = loomfox_core::hire::soul_prompt(&name, &role, &values.instructions);
        let (who, task) = match self.ask_writer(prompt, cx) {
            Ok(started) => started,
            Err(error) => {
                self.co.error = Some(error);
                cx.notify();
                return;
            },
        };
        self.ws.soul_run += 1;
        let run = self.ws.soul_run;
        self.ws.soul_busy = Some(who.clone());
        self.co.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.and_then(|reply| loomfox_core::hire::parse_soul(&reply, &name));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.ws.soul_run != run {
                    return;
                }
                this.ws.soul_busy = None;
                match result {
                    Ok(soul) => {
                        this.ws.soul.update(cx, |input, cx| input.set_text(soul, window, cx));
                        this.ws.soul_draft = Some(who);
                    },
                    Err(error) => this.co.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// soul.md's header right side: Generate for an empty soul, else whether it is saved.
    pub(in crate::shell) fn soul_state(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let typed = self.ws.soul.read(cx).text().trim().to_string();
        let saved = self.co.bot.draft.saved.soul.trim().to_string();
        if let Some(who) = &self.ws.soul_busy {
            return div().text_xs().text_color(theme.muted_foreground).child(t!("bot.writing", who = who).to_string()).into_any_element();
        }
        if typed.is_empty() && saved.is_empty() {
            return probed(
                "worker-soul-generate",
                Button::new("worker-soul-generate", t!("bot.generate").to_string())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|this, _, window, cx| this.generate_bot_soul(window, cx))),
            );
        }
        let word = match &self.ws.soul_draft {
            Some(who) => t!("bot.drafted_by", who = who).to_string(),
            None if typed != saved => t!("bot.edited_word").to_string(),
            None => t!("bot.saved_word").to_string(),
        };
        div().text_xs().text_color(theme.muted_foreground).child(word).into_any_element()
    }

    /// Profile's Instructions card: AGENTS.md, as the soul is drawn.
    pub(in crate::shell) fn bot_instructions(&self, folder: &str, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .min_h(px(48.0))
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("bot.instructions").to_string()))
                    .child(div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(format!("{folder}AGENTS.md"))),
            )
            // The text starts at the card title's inset.
            .child(div().px_4().py_3().child(probed("worker-instructions", self.ws.instructions.clone())))
            .into_any_element()
    }

    /// Profile's Identity card: the portrait (and its picker), name, role, manager, and what
    /// is read only (when it joined, this month, its folder).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn bot_identity(
        &self,
        company: &CompanyView,
        fox: &FoxView,
        facts: Vec<(gpui::SharedString, AnyElement)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let edit = &self.co.bot.draft.edit;
        let row = |label: gpui::SharedString, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_1p5()
                .text_sm()
                .child(div().w(px(96.0)).flex_none().text_color(theme.muted_foreground).child(label))
                .child(div().flex_1().min_w_0().child(value))
                .into_any_element()
        };
        // Reports to: you, or another bot that isn't a hire waiting.
        let manager = (edit.reports_to != GOD && !edit.reports_to.is_empty()).then(|| company.profile(&edit.reports_to)).flatten();
        let trigger = div()
            .id("worker-reports")
            .w_full()
            .h(px(30.0))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .child(match manager {
                Some(manager) => fox_badge(&manager.name, manager.portrait.as_ref(), 18.0),
                None => you_avatar(18.0, theme),
            })
            .child(div().flex_1().min_w_0().truncate().text_sm().child(manager.map(|m| m.name.clone()).unwrap_or_else(|| t!("common.you").to_string())))
            .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let mut reports = DropdownMenu::new("worker-reports-menu", self.ws.reports_open)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(220.0))
            .trigger(probed("worker-reports", trigger))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ws.reports_open = *open;
                cx.notify();
            }));
        let choices = std::iter::once((GOD.to_string(), t!("common.you").to_string()))
            .chain(company.profiles.iter().filter(|p| p.id != fox.id && !p.pending).map(|p| (p.id.clone(), p.name.clone())));
        for (to, label) in choices {
            let on = edit.reports_to == to;
            reports = reports.item(MenuItem::new(label).checked(on).on_select(cx.listener(move |this, _, _, cx| {
                this.ws.reports_open = false;
                let refusal = this.current_company().and_then(|c| crate::shell::pages::org_chart::loop_refusal(c, &this.co.bot.fox, &to));
                match refusal {
                    Some(refusal) => this.co.error = Some(refusal),
                    None => {
                        this.co.error = None;
                        this.co.bot.draft.edit.reports_to = to.clone();
                    },
                }
                cx.notify();
            })));
        }
        let mut rows = vec![
            row(t!("bot.name").into(), probed("worker-name", self.ws.name.clone()).into_any_element()),
            row(t!("bot.role").into(), probed("worker-role", self.ws.role.clone()).into_any_element()),
            row(t!("bot.reports_to").into(), reports.into_any_element()),
        ];
        rows.extend(facts.into_iter().map(|(label, value)| row(label, value)));
        let portrait_open = self.co.bot.portrait_open;
        let change = probed(
            "worker-portrait",
            Button::new("worker-portrait", if portrait_open { t!("bot.f_done").to_string() } else { t!("bot.portrait_change").to_string() })
                .variant(ButtonVariant::Link)
                .size(ButtonSize::Xs)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.co.bot.portrait_open = !this.co.bot.portrait_open;
                    this.warm_tints(this.ws.picker.tint, cx);
                    cx.notify();
                })),
        );
        let current = match self.ws.picker.choice {
            Choice::Sample(ix) => Some(ix),
            _ => None,
        };
        let picker = portrait_open.then(|| {
            let circles = (0..SAMPLES.len()).map(|ix| {
                let on = current == Some(ix);
                div()
                    .id(("worker-portrait-sample", ix))
                    .flex_none()
                    .size(px(32.0))
                    .rounded_full()
                    .overflow_hidden()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                    .child(img(tint_thumb(ix, self.ws.picker.tint)).size_full().rounded_full())
                    .on_click(cx.listener(move |this, _, _, cx| this.bot_portrait(Choice::Sample(ix), cx)))
            });
            let upload = matches!(self.ws.picker.choice, Choice::Upload { .. }).then(|| {
                probed(
                    "worker-portrait-use",
                    Button::new("worker-portrait-use", t!("bot.portrait_use").to_string()).size(ButtonSize::Xs).on_click(cx.listener(|this, _, _, cx| {
                        let choice = this.ws.picker.choice.clone();
                        this.bot_portrait(choice, cx);
                    })),
                )
            });
            div()
                .px_4()
                .pb_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .on_children_prepainted(|bounds, _, _| crate::probe::record_all("worker-portrait-sample-", &bounds))
                        .children(circles),
                )
                // A sample on another tint saves at once, as a sample does.
                .children(self.tint_swatches("worker-portrait-tint", &self.ws.picker, |this| &mut this.ws.picker, |this, cx| {
                    let choice = this.ws.picker.choice.clone();
                    this.bot_portrait(choice, cx);
                }, cx))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(probed(
                            "worker-portrait-upload",
                            Button::new("worker-portrait-upload", t!("bot.upload").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Xs).on_click(
                                cx.listener(|this, _, window, cx| this.upload_portrait(|this| &mut this.ws.picker, window, cx)),
                            ),
                        ))
                        .child(probed(
                            "worker-portrait-generate",
                            Button::new("worker-portrait-generate", t!("bot.generate").to_string()).variant(ButtonVariant::Ghost).size(ButtonSize::Xs).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.ws.picker.shuffle();
                                    let choice = this.ws.picker.choice.clone();
                                    this.bot_portrait(choice, cx);
                                }),
                            ),
                        ))
                        .children(upload),
                )
                .children(self.ws.picker.error.clone().map(|error| div().text_xs().text_color(theme.destructive).child(error)))
        });
        boxed(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(fox_badge(&fox.name, fox.portrait.as_ref(), 24.0))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("bot.identity").to_string())),
            Some(change),
            div().py_2().flex().flex_col().children(picker).children(rows),
            theme,
        )
    }

    /// Profile's Agent card: which agent it runs, the model, and how many tasks at once.
    pub(in crate::shell) fn bot_agent(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let edit = &self.co.bot.draft.edit;
        let agent = self.agents.worker_agent(&edit.agent);
        let spec = self.agents.spec(&agent).cloned();
        let recommended = self.agents.recommended().map(|spec| spec.id.clone());
        let installed = self.installed_agents();
        let chips = self.agents.for_workers(&agent).into_iter().enumerate().map(|(ix, choice)| {
            let missing = self.agents.detected && !installed.iter().any(|spec| spec.id == choice.id);
            let badge = recommended.as_deref() == Some(choice.id.as_str());
            let id = choice.id.clone();
            agent_choice(("worker-agent", ix), &choice.id, &choice.name, agent == choice.id, theme)
                .when(badge, |this| this.child(div().text_xs().text_color(brand::apricot()).child(t!("bot.recommended").to_string())))
                .when(missing, |this| this.child(div().text_xs().text_color(theme.muted_foreground).child(t!("bot.not_installed").to_string())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let draft = &mut this.co.bot.draft.edit;
                    if draft.agent != id {
                        draft.agent = id.clone();
                        // A model of another agent's would not start.
                        draft.model = String::new();
                        this.ws.model.update(cx, |input, cx| input.prefill("", cx));
                        // An agent with no Ollama option runs on its own cloud.
                        if this.agents.spec(&id).is_none_or(|spec| spec.caps.ollama == loomfox_core::agents::Ollama::None) {
                            this.co.bot.draft.edit.runs_on = loomfox_core::ollama::RunsOn::Cloud;
                        }
                    }
                    cx.notify();
                }))
        });
        let model = edit.model.clone();
        let listed = models(spec.as_ref());
        let shown = listed.iter().find(|(id, _)| *id == model).map(|(_, label)| label.to_string()).unwrap_or_else(|| {
            if model.is_empty() { t!("bot.agent_default").to_string() } else { model.clone() }
        });
        let mut menu = DropdownMenu::new("worker-model-menu", self.ws.model_open)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("worker-model", select_trigger("worker-model", shown, theme)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ws.model_open = *open;
                cx.notify();
            }));
        for (id, label) in listed {
            menu = menu.item(MenuItem::new(*label).checked(model == *id).on_select(cx.listener(move |this, _, _, cx| {
                this.ws.model_open = false;
                this.co.bot.draft.edit.model = id.to_string();
                cx.notify();
            })));
        }
        let on_ollama = edit.runs_on == loomfox_core::ollama::RunsOn::Ollama;
        let model_field = if on_ollama {
            probed("worker-model", self.ws.model.clone()).into_any_element()
        } else if !listed.is_empty() {
            menu.into_any_element()
        } else if model_typed(spec.as_ref()) {
            probed("worker-model", self.ws.model.clone()).into_any_element()
        } else {
            probed(
                "worker-model",
                div().h(px(30.0)).flex().items_center().text_sm().text_color(theme.muted_foreground).child(t!("bot.model_in_agent").to_string()),
            )
            .into_any_element()
        };
        let max = edit.max_tasks;
        let mut max_menu = DropdownMenu::new("worker-max-menu", self.ws.max_open)
            .side(Side::Bottom)
            .width(px(80.0))
            .trigger(probed("worker-max", div().w(px(64.0)).child(select_trigger("worker-max", max.to_string(), theme))))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ws.max_open = *open;
                cx.notify();
            }));
        for n in 1..=5u32 {
            max_menu = max_menu.item(MenuItem::new(n.to_string()).checked(max == n).on_select(cx.listener(move |this, _, _, cx| {
                this.ws.max_open = false;
                this.co.bot.draft.edit.max_tasks = n;
                cx.notify();
            })));
        }
        let label = |text: String| div().w(px(96.0)).flex_none().text_sm().text_color(theme.muted_foreground).child(text);
        let line = || div().flex().items_center().gap_3().px_4().py_1p5();
        // An agent whose interactive CLI reads your own config (Codex): with no model from
        // Loomfox, whatever model is set there runs.
        let globe_default = spec.as_ref().is_some_and(|spec| spec.caps.globe_model)
            && !on_ollama
            && model.is_empty()
            && self.current_company().is_none_or(|c| loomfox_core::worker::globe_model(&c.path, &agent).is_none());
        let codex_note = globe_default.then(|| {
            let name = spec.as_ref().map(|spec| spec.name.clone()).unwrap_or_default();
            crate::shell::templates::companies::probed_wide("worker-codex-default", div().px_4().text_xs().text_color(theme.muted_foreground).child(t!("bot.uses_default_model", name = name).to_string()))
        });
        // Only agents that start clean (Claude Code's settings sources) have the switch.
        let setup = spec.as_ref().is_some_and(|spec| spec.caps.clean_settings).then(|| {
            let on = edit.use_user_setup;
            let home = loomfox_core::platform::home().map(std::path::PathBuf::from);
            let unreadable = !on && home.as_deref().is_some_and(|home| loomfox_core::worker::carried(home).unreadable);
            div()
                .px_4()
                .pt_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(crate::shell::pages::hire_page::user_setup_toggle(
                    "worker-user-setup",
                    on,
                    theme,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.co.bot.draft.edit.use_user_setup = *on;
                        cx.notify();
                    }),
                ))
                .when(unreadable, |this| {
                    this.child(probed(
                        "worker-settings-unreadable",
                        div()
                            .text_xs()
                            .text_color(brand::fox_orange())
                            .child(t!("bot.settings_unreadable").to_string()),
                    ))
                })
        });
        boxed(
            div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("bot.agent").to_string()),
            None,
            div()
                .py_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .px_4()
                        .pb_1()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .on_children_prepainted(|bounds, _, _| crate::probe::record_all("worker-agent-", &bounds))
                        .children(chips),
                )
                .children(self.bot_runs_on(spec.as_ref(), theme, cx))
                .child(line().child(label(t!("bot.model").to_string())).child(div().flex_1().min_w_0().child(model_field)))
                .children(self.bot_ollama_notes(on_ollama, &model, theme))
                .children(codex_note)
                .child(
                    line()
                        .child(label(t!("bot.runs_at_most").to_string()))
                        .child(max_menu)
                        .child(div().text_sm().text_color(theme.muted_foreground).child(if max == 1 { t!("bot.at_once_one").to_string() } else { t!("bot.at_once_other").to_string() })),
                )
                .children(setup),
            theme,
        )
    }

    /// The Agent card's Runs on line: the agent's own cloud or Ollama. Only an agent that can
    /// run on Ollama (Claude Code, Codex) has it.
    fn bot_runs_on(&self, spec: Option<&loomfox_agents::catalog::AgentSpec>, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        use loomfox_core::ollama::RunsOn;
        let spec = spec.filter(|spec| spec.caps.ollama != loomfox_core::agents::Ollama::None)?;
        let now = self.co.bot.draft.edit.runs_on;
        let cloud = t!("bot.runs_on_cloud", name = spec.name).to_string();
        let shown = match now {
            RunsOn::Cloud => cloud.clone(),
            RunsOn::Ollama => t!("bot.runs_on_ollama").to_string(),
        };
        let mut menu = DropdownMenu::new("worker-runs-on-menu", self.ws.runs_on_open)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("worker-runs-on", select_trigger("worker-runs-on", shown, theme)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.ws.runs_on_open = *open;
                cx.notify();
            }));
        for (choice, words) in [(RunsOn::Cloud, cloud), (RunsOn::Ollama, t!("bot.runs_on_ollama").to_string())] {
            menu = menu.item(MenuItem::new(words).checked(now == choice).on_select(cx.listener(move |this, _, _, cx| {
                this.ws.runs_on_open = false;
                let draft = &mut this.co.bot.draft.edit;
                if draft.runs_on != choice {
                    draft.runs_on = choice;
                    // A cloud model means nothing to Ollama, and a tag nothing to the cloud.
                    draft.model = String::new();
                    this.ws.model.update(cx, |input, cx| input.prefill("", cx));
                }
                cx.notify();
            })));
        }
        let label = div().w(px(96.0)).flex_none().text_sm().text_color(theme.muted_foreground).child(t!("bot.runs_on").to_string());
        Some(div().flex().items_center().gap_3().px_4().py_1p5().child(label).child(div().flex_1().min_w_0().child(menu)).into_any_element())
    }

    /// Under the model of a bot on Ollama: what to type, where it runs (this computer, another
    /// one, or Ollama's cloud for a `:cloud` tag), and the context length its agent needs.
    fn bot_ollama_notes(&self, on_ollama: bool, model: &str, theme: &Theme) -> Vec<AnyElement> {
        let Some(company) = self.current_company().filter(|_| on_ollama) else {
            return Vec::new();
        };
        let model = model.trim();
        let note = |id: &'static str, text: String| crate::shell::templates::companies::probed_wide(id, div().px_4().text_xs().text_color(theme.muted_foreground).child(text));
        let place = match loomfox_core::ollama::host_for(&company.path) {
            _ if model.is_empty() => t!("bot.ollama_tag").to_string(),
            _ if loomfox_core::ollama::on_ollama_cloud(model) => t!("bot.ollama_cloud", model = model).to_string(),
            Ok(host) if loomfox_core::ollama::is_loopback(&host) => t!("bot.ollama_here", host = host).to_string(),
            Ok(host) => t!("bot.ollama_there", host = host).to_string(),
            Err(error) => error,
        };
        // Full width (probed_wide), so each line wraps at the card's edge instead of running past it.
        vec![note("worker-ollama-place", place), note("worker-ollama-context", t!("bot.ollama_context").to_string())]
    }

    /// Profile's last card: Pause (or Resume) and Remove, both at once.
    pub(in crate::shell) fn bot_remove(&self, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let paused = self.workers.paused.contains(&fox.id);
        let name = fox.name.clone();
        let id = fox.id.clone();
        let remove_id = fox.id.clone();
        boxed(
            div().text_sm().font_weight(FontWeight::SEMIBOLD).child(if self.in_bot_sheet() { t!("bot_card.pause_title") } else { t!("bot.pause_or_remove") }.to_string()),
            None,
            div()
                .p_4()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(probed(
                    "worker-pause",
                    Button::new("worker-pause", if paused { t!("bot.resume_name", name = name).to_string() } else { t!("bot.pause_name", name = name).to_string() })
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if paused {
                                this.resume(&id, cx);
                            } else {
                                this.pause_worker(&id, cx);
                            }
                        })),
                ))
                .when(!self.in_bot_sheet(), |this| this.child(probed(
                    "worker-remove",
                    Button::new("worker-remove", t!("bot.remove_name", name = name).to_string())
                        .variant(ButtonVariant::Destructive)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_fire(&remove_id, None, cx);
                        })),
                ))),
            theme,
        )
    }

    /// The Browser tab: the sites it may open, what it may do there, its sign-ins, and
    /// passwords and safety. Choices go into the draft; sites and sign-ins are added and
    /// removed at once.
    pub(in crate::shell) fn bot_browser_tab(&self, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rules = self.co.bot.draft.edit.browser.clone();
        div()
            .max_w(px(760.0))
            .child(self.ws_browser(&fox.name, &fox.name, &rules, theme, cx))
            .into_any_element()
    }
}

/// A bordered card with a header line, as the bot page's other cards are drawn.
fn boxed(title: impl IntoElement, right: Option<AnyElement>, body: impl IntoElement, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(brand::panel_raised())
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_h(px(48.0))
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().flex().items_center().gap_2().child(title))
                .children(right),
        )
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn job(company: &Path, fox: usize) -> PortraitJob {
        PortraitJob { company: company.into(), fox: "wren".into(), source: PortraitSource::Sample { fox, tint: 0 } }
    }

    /// Clicking through samples fast: one write runs, the newest waits behind it and replaces
    /// older waiting ones, and the file ends as the last click chose.
    #[test]
    fn clicking_through_samples_writes_the_last_one_clicked() {
        let tmp = tempfile::tempdir().unwrap();
        let company = tmp.path();
        std::fs::create_dir_all(company.join("foxes/wren")).unwrap();
        std::fs::write(company.join("foxes/wren/fox.toml"), "name = \"Wren\"\n").unwrap();
        let mut writes = PortraitWrites::default();
        let mut started = Vec::new();
        for ix in [1, 2, 3, 4] {
            started.extend(writes.submit(job(company, ix)).map(|job| job.source.portrait().bytes));
        }
        assert_eq!(started, [SAMPLES[1].to_vec()], "only the first click starts a write");
        let mut order = Vec::new();
        while let Some(next) = writes.finish() {
            order.push(next.source.portrait().bytes);
        }
        assert_eq!(order, [SAMPLES[4].to_vec()], "the clicks between are dropped");
        assert!(writes.submit(job(company, 5)).is_some(), "idle again");
        loomfox_core::fox::set_portrait(company, "wren", &PortraitSource::Sample { fox: 4, tint: 0 }.portrait()).unwrap();
        assert_eq!(std::fs::read(company.join("foxes/wren/portrait.png")).unwrap(), SAMPLES[4]);
    }

    /// A tint is made once and shared: the grid never waits for it (it shows the art as drawn
    /// until it is ready), and the file saved is the same image the grid shows.
    #[test]
    fn a_tint_is_made_once_and_the_grid_does_not_wait_for_it() {
        // Tint 7 is used by no other test.
        let tint = 7;
        let drawn = crate::shell::molecules::portraits::sample_image(2);
        assert!(!crate::shell::pages::hire_onboard::tint_warm(tint));
        assert!(Arc::ptr_eq(&tint_thumb(2, tint), &drawn), "not made yet: the art as drawn");
        crate::shell::pages::hire_onboard::warm_tint(tint);
        assert!(crate::shell::pages::hire_onboard::tint_warm(tint));
        let shown = tint_thumb(2, tint);
        assert!(!Arc::ptr_eq(&shown, &drawn));
        assert!(Arc::ptr_eq(&shown, &tint_thumb(2, tint)), "the same image every draw: never decoded twice");
        assert_eq!(shown.bytes(), tinted_png(2, tint).as_slice());
        assert_ne!(tinted_png(2, tint), SAMPLES[2]);
    }

    #[test]
    fn every_old_settings_section_opens_its_tab() {
        // The old Settings page's sections, in order.
        let old = ["Identity", "Agent", "Skills", "Connectors", "Memory", "Budget", "Browser", "Remove"];
        let tabs: Vec<BotTab> = old.iter().map(|section| settings_tab(section)).collect();
        assert_eq!(
            tabs,
            [
                BotTab::Profile,
                BotTab::Profile,
                BotTab::Memory,
                BotTab::Connectors,
                BotTab::Memory,
                BotTab::Budget,
                BotTab::Browser,
                BotTab::Profile,
            ]
        );
        assert_eq!(settings_tab(""), BotTab::Profile);
    }
}
