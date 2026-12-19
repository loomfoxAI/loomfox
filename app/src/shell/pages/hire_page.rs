//! Settings › Hire a worker: a page in place of the old dialog. "Describe who you need" asks the
//! company's CEO worker (else the default agent) for a draft that fills every section; role chips
//! start from a template; "Suggest" and "Write for me" fill one field. Nothing is written until
//! Hire is pressed, and the whole worker is then written at once ([`fox::create_fox`]).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{AnyElement, App, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_agents::catalog::AgentSpec;
use loomfox_core::agents::FolderTrust;
use loomfox_core::fox::{self, GOD};
use loomfox_core::hire::{self, Draft, Offer};
use loomfox_core::skills::{self, LevelSkill};
use loomfox_core::worker::{self, ASK_BEFORE};

use crate::shell::Shell;
use crate::shell::pages::onboarding::{chalk_button, pill_button, probed};
use crate::shell::pages::settings_page::SettingsSection;
use crate::shell::organisms::worker_settings::{
    agent_choice, field, field_row, initials_tile, model_typed, models, pill_chip, section, select_trigger, suggested, tag, text_row,
};
use crate::tokens::brand;
use crate::tokens::icons::{SPARKLES, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::Side;
use crate::ui::switch::Switch;
use crate::ui::textarea::Textarea;

/// The width of the Hire page's column, footer included.
pub(in crate::shell) const HIRE_COLUMN: f32 = 720.0;

/// How long a draft may take.
pub(in crate::shell) const DRAFT_TIMEOUT: Duration = Duration::from_secs(120);

/// Briefs offered under "Try:".
const TRIES: [&str; 3] = [
    "Someone to keep our docs and changelog up to date",
    "A backend engineer for our API, careful with migrations",
    "A researcher who reads competitors' launches every week",
];

/// Names "Suggest" offers, in order, skipping taken ones.
pub(in crate::shell) const NAMES: [&str; 16] =
    ["Fern", "Juniper", "Wren", "Ash", "Hazel", "Rowan", "Sage", "Bram", "Ivy", "Linden", "Moss", "Quill", "Reed", "Sorrel", "Tansy", "Yarrow"];

/// The Hire page's state beyond the shared New worker form (`Shell::new_fox`).
pub(in crate::shell) struct HireUi {
    pub brief: Entity<TextInput>,
    pub instructions: Entity<TextInput>,
    /// Its SOUL.md: who it is. Empty on Hire: the starter ([`fox::soul_starter`]).
    pub soul: Entity<TextInput>,
    pub monthly: Entity<TextInput>,
    pub per_task: Entity<TextInput>,
    /// Library skills to link, by name.
    pub library: BTreeSet<String>,
    /// Connector ids: the company's, or the list's (added to the company on hire).
    pub connectors: Vec<String>,
    pub read_only: Vec<String>,
    pub ask_before: Vec<String>,
    pub max_tasks: u32,
    /// "Use my Claude Code setup" (off: a clean session).
    pub use_user_setup: bool,
    /// You let its agent work in this company's channel folders: given here, once, so a channel
    /// post never meets the agent's trust prompt ([`loomfox_core::folder_trust`]). Off until you
    /// turn it on.
    pub trust_folders: bool,
    pub model: String,
    pub model_open: bool,
    /// The model, for an agent whose models are typed in ([`model_typed`]).
    pub model_text: Entity<TextInput>,
    /// Bumped by every Generate and Write for me, and when the page closes: a reply for an
    /// older number is dropped.
    pub run: u64,
    /// What is being asked for, while an agent works on it.
    pub busy: Option<String>,
    pub error: Option<String>,
    /// The next name "Suggest" tries.
    pub next_name: usize,
    /// The mode the page was opened from (Settings lives in Code), returned to on close.
    pub back: Option<usize>,
    /// The template the form was filled from, by id.
    pub template: Option<String>,
    /// Its preset skills to link (all of them unless turned off).
    pub presets: BTreeSet<String>,
    /// What's your goal? and Make it yours, over the page.
    pub onboard: super::hire_onboard::OnboardUi,
}

impl HireUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            brief: cx.new(|cx| Textarea::new(cx).placeholder("e.g. Someone to keep our docs up to date, who checks every claim against the code")),
            instructions: cx.new(|cx| {
                Textarea::new(cx).placeholder("How this bot should work: what it owns, what to check, what to avoid.")
            }),
            soul: cx.new(|cx| {
                Textarea::new(cx).placeholder("Who this bot is: temperament, voice, what it cares about. Left empty, it starts with headings to fill in.")
            }),
            monthly: cx.new(|cx| TextInput::new(cx).placeholder("No limit")),
            per_task: cx.new(|cx| TextInput::new(cx).placeholder("No limit")),
            model_text: cx.new(|cx| TextInput::new(cx).placeholder("The agent's default")),
            library: BTreeSet::new(),
            connectors: Vec::new(),
            read_only: Vec::new(),
            ask_before: Vec::new(),
            max_tasks: 1,
            use_user_setup: false,
            trust_folders: false,
            model: String::new(),
            model_open: false,
            run: 0,
            busy: None,
            error: None,
            next_name: 0,
            back: None,
            template: None,
            presets: BTreeSet::new(),
            onboard: super::hire_onboard::OnboardUi::new(cx),
        }
    }
}

/// Whole dollars from a budget field ("" or "No limit": none).
fn dollars(text: &str) -> Result<Option<u32>, String> {
    let text = text.trim().trim_start_matches('$');
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<f64>() {
        Ok(usd) if usd.is_finite() && usd > 0.0 => Ok(Some(usd.round() as u32)),
        _ => Err(format!("\"{text}\" isn't an amount in dollars.")),
    }
}

/// The skills in the library (`~/.agents/skills`).
pub(in crate::shell) fn library() -> Vec<LevelSkill> {
    skills::home().map(|home| skills::level_skills(&skills::store(&home))).unwrap_or_default()
}

/// Where an agent's program is, and the PATH to run it with. With `LOOMFOX_AGENT_PATH` set (tests
/// and screenshots) only those folders are searched, so a missing stub never falls back to a
/// real agent.
pub(in crate::shell) fn agent_program(command: &str) -> Result<(PathBuf, String), String> {
    let missing = || format!("{command} isn't installed. Install it in Settings › Agents, or fill the form yourself.");
    if let Some(stubs) = std::env::var("LOOMFOX_AGENT_PATH").ok().map(|path| path.trim().to_string()).filter(|path| !path.is_empty()) {
        let program = loomfox_agents::catalog::find_on_path(command, &stubs).ok_or_else(missing)?;
        return Ok((program, format!("{stubs}:/usr/bin:/bin")));
    }
    let path = loomfox_agents::catalog::login_path().unwrap_or_else(|| "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin".into());
    let program = loomfox_agents::catalog::find_on_path(command, &path).ok_or_else(missing)?;
    Ok((program, path))
}

/// Who writes a draft: (who, for the progress line), the agent id, its program's command, model
/// and instructions.
pub(in crate::shell) struct Writer {
    pub who: String,
    /// The agent's capabilities: how its one-shot call is made.
    pub caps: &'static loomfox_core::agents::Caps,
    pub command: String,
    pub model: String,
    /// The effort or reasoning level to ask for (`""`: the agent's own).
    pub effort: String,
    pub system: String,
}

impl Shell {
    /// Opens Settings › Hire a worker, reporting to `reports_to` (else you).
    pub(in crate::shell) fn open_hire(&mut self, reports_to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_new_fox(window, cx);
        if let Some(to) = reports_to {
            self.new_fox.reports_to = to;
        }
        let hire = &mut self.hire;
        hire.run += 1;
        hire.busy = None;
        hire.error = None;
        hire.library.clear();
        hire.template = None;
        hire.presets.clear();
        hire.onboard.step = None;
        hire.connectors.clear();
        hire.read_only.clear();
        hire.ask_before = vec!["merge".into(), "spend".into()];
        hire.max_tasks = 1;
        hire.model.clear();
        for input in [&hire.brief, &hire.instructions, &hire.soul, &hire.monthly, &hire.per_task, &hire.model_text] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        if !self.agent_settings.open {
            self.hire.back = Some(self.mode);
        }
        self.open_settings_section(SettingsSection::Hire, window, cx);
        self.new_fox.open = true;
        // Every hire starts from a goal, then a face; the page under it is where "Describe who
        // you need instead" and Start from scratch land.
        if !loomfox_core::bots::templates().is_empty() {
            self.open_onboard(window, cx);
            self.hire.onboard.cancels = true;
        } else {
            let handle = gpui::Focusable::focus_handle(self.hire.brief.read(cx), cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// What the company offers a draft.
    fn hire_offer(&self) -> Offer {
        let Some(company) = self.current_company() else { return Offer::default() };
        let mut connectors: Vec<(String, String)> =
            worker::connectors(&company.path).into_iter().map(|c| (c.id, c.name)).collect();
        for entry in worker::catalog() {
            if !connectors.iter().any(|(id, _)| *id == entry.id) {
                connectors.push((entry.id.clone(), entry.name.clone()));
            }
        }
        Offer {
            company: company.name.clone(),
            taken: company.profiles.iter().map(|fox| fox.name.clone()).collect(),
            agents: self
                .installed_agents()
                .into_iter()
                .filter(|spec| spec.enabled)
                .map(|spec| (spec.id, spec.name))
                .collect(),
            skills: library().into_iter().map(|skill| skill.name).collect(),
            connectors,
        }
    }

    /// The company's lead (`CompanyView::lead`) when it has one, else the chosen agent when it
    /// answers one-shot calls, else the default installed agent that does, else the first
    /// installed that does.
    pub(in crate::shell) fn hire_writer(&self) -> Result<Writer, String> {
        let company = self.current_company().ok_or("Open a company first.")?;
        self.hire_writer_in(company)
    }

    /// [`Self::hire_writer`] for `company`, whichever company is shown.
    pub(in crate::shell) fn hire_writer_in(&self, company: &crate::data::CompanyView) -> Result<Writer, String> {
        if let Some(ceo) = company.lead(None) {
            return self.writer_for(&company.path, ceo);
        }
        let installed: Vec<AgentSpec> =
            self.installed_agents().into_iter().filter(|spec| spec.caps.one_shot.answers()).collect();
        let default = self.agents.default_agent().map(|spec| spec.id);
        let spec = installed
            .iter()
            .find(|spec| Some(spec.id.as_str()) == self.new_fox.agent.as_deref())
            .or_else(|| installed.iter().find(|spec| Some(&spec.id) == default.as_ref()))
            .or_else(|| installed.first())
            .ok_or_else(|| self.cant_generate())?;
        Ok(Writer {
            who: spec.name.clone(),
            caps: spec.caps,
            command: spec.command.clone(),
            model: String::new(),
            effort: String::new(),
            system: String::new(),
        })
    }

    /// Why nothing can be generated: no installed agent answers one-shot calls. Names the ones
    /// that do.
    fn cant_generate(&self) -> String {
        match self.one_shot_agents().as_slice() {
            [] => hire::CANT_GENERATE.to_string(),
            names => format!("Generating needs {}. Install one in Settings › Agents, or fill the form yourself.", names.join(" or ")),
        }
    }

    /// The agents that answer one-shot calls, one name per program (Claude Agent Teams is Claude
    /// Code).
    fn one_shot_agents(&self) -> Vec<String> {
        let mut programs: Vec<&str> = Vec::new();
        self.agents
            .specs
            .iter()
            .filter(|spec| spec.caps.one_shot.answers())
            .filter(|spec| {
                let first = !programs.contains(&spec.command.as_str());
                programs.push(&spec.command);
                first
            })
            .map(|spec| spec.name.clone())
            .collect()
    }

    /// `fox` as the writer: its agent, model and instructions. A bot on an agent with no
    /// one-shot mode can't be one: the message names its agent and the ones to switch to.
    pub(in crate::shell) fn writer_for(&self, company: &std::path::Path, fox: &crate::data::FoxView) -> Result<Writer, String> {
        self.writer_on(company, fox, &self.agents.worker_agent(&fox.agent))
    }

    /// [`Self::writer_for`] on `agent` (a DM may pick another agent than the bot's own): the
    /// same soul and instructions, that agent's one-shot call, and the bot's model only on its
    /// own agent.
    pub(in crate::shell) fn writer_on(&self, company: &std::path::Path, fox: &crate::data::FoxView, agent: &str) -> Result<Writer, String> {
        if agent.is_empty() {
            return Err(self.agents.no_agent());
        }
        let spec = self.agents.spec(agent).ok_or_else(|| format!("{} runs an agent Loomfox doesn't know.", fox.name))?;
        if !spec.caps.one_shot.answers() {
            return Err(hire::cant_write_as(&fox.name, &spec.name, &self.one_shot_agents()));
        }
        let own = self.agents.worker_agent(&fox.agent) == agent;
        Ok(Writer {
            who: fox.name.clone(),
            caps: spec.caps,
            command: spec.command.clone(),
            model: if own { worker::model(company, &fox.id) } else { String::new() },
            effort: String::new(),
            // Who it is first, then how it works: the same order its sessions get.
            system: worker::settings(company, &fox.id)
                .map(|s| worker::system_prompt(&s.soul, &s.instructions, &[], &[], ""))
                .unwrap_or_default(),
        })
    }

    /// Starts one call to the writer ([`Shell::hire_writer`]) off the UI thread: who it is, and
    /// its reply to come.
    pub(in crate::shell) fn ask_writer(
        &self,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Result<(String, gpui::Task<Result<String, String>>), String> {
        let writer = self.hire_writer()?;
        Self::ask_as(writer, prompt, cx)
    }

    /// Starts one no-tools call to `writer` off the UI thread: who it is, and its reply to come.
    pub(in crate::shell) fn ask_as(
        writer: Writer,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Result<(String, gpui::Task<Result<String, String>>), String> {
        Self::ask_as_reading(writer, prompt, None, cx)
    }

    /// [`Self::ask_as`] that may also open the files under `reading` (read-only: see
    /// [`hire::one_shot_call`]); `reading` is a private copy of the files
    /// ([`loomfox_core::dm_read`]), removed when the call ends.
    pub(in crate::shell) fn ask_as_reading(
        writer: Writer,
        prompt: String,
        reading: Option<loomfox_core::dm_read::DmRead>,
        cx: &mut Context<Self>,
    ) -> Result<(String, gpui::Task<Result<String, String>>), String> {
        let scratch = hire::scratch_dir(&crate::ui_state::state_dir().unwrap_or_else(std::env::temp_dir));
        let call = hire::one_shot_call(writer.caps, &writer.model, &writer.effort, &writer.system, &prompt, reading.as_ref().map(|read| read.dir()), &scratch)?;
        let command = writer.command.clone();
        let task = cx.background_executor().spawn(async move {
            // Held until the call ends, even when it is dropped: then the copies go.
            let _reading = reading;
            let (program, path) = agent_program(&command)?;
            hire::run_call(&program, &call, &path, DRAFT_TIMEOUT)
        });
        Ok((writer.who, task))
    }

    /// Runs one agent call off the UI thread; `done` gets its reply unless the page has moved on.
    fn hire_ask(
        &mut self,
        busy: String,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (who, task) = match self.ask_writer(prompt, cx) {
            Ok(started) => started,
            Err(error) => {
                self.hire.error = Some(error);
                cx.notify();
                return;
            },
        };
        self.hire.run += 1;
        let run = self.hire.run;
        self.hire.busy = Some(busy.replace("{who}", &who));
        self.hire.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.hire.run != run {
                    return;
                }
                this.hire.busy = None;
                match result {
                    Ok(reply) => done(this, reply, window, cx),
                    Err(error) => this.hire.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Generate worker": a draft from the brief fills every section.
    fn hire_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let brief = self.hire.brief.read(cx).text().trim().to_string();
        if brief.is_empty() {
            self.hire.error = Some("Describe who you need first, or start from a role below.".into());
            cx.notify();
            return;
        }
        let offer = self.hire_offer();
        let prompt = hire::draft_prompt(&brief, &offer);
        self.hire_ask("{who} is drafting a bot…".into(), prompt, window, cx, move |this, reply, window, cx| {
            match hire::parse_draft(&reply, &offer) {
                Ok(draft) => this.hire_apply(draft, window, cx),
                Err(error) => this.hire.error = Some(error),
            }
        });
    }

    /// Fills the form from a draft. A taken name gets a number.
    fn hire_apply(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let taken: Vec<String> = self.current_company().map(|c| c.profiles.iter().map(|f| f.name.to_lowercase()).collect()).unwrap_or_default();
        let mut name = draft.name.clone();
        let mut n = 2;
        while taken.contains(&name.to_lowercase()) {
            name = format!("{} {n}", draft.name);
            n += 1;
        }
        self.new_fox.name.update(cx, |input, cx| input.set_text(name, window, cx));
        self.new_fox.role.update(cx, |input, cx| input.set_text(draft.role.clone(), window, cx));
        self.new_fox.memory.update(cx, |input, cx| input.set_text(draft.memory.clone(), window, cx));
        if !draft.agent.is_empty() {
            self.new_fox.agent = Some(draft.agent.clone());
            self.hire.model.clear();
        }
        self.new_fox.portrait.shuffle();
        self.hire.instructions.update(cx, |input, cx| input.set_text(draft.instructions.clone(), window, cx));
        self.hire.soul.update(cx, |input, cx| input.set_text(draft.soul.clone(), window, cx));
        self.hire.library = draft.skills.into_iter().collect();
        self.hire.connectors = draft.connectors;
        self.hire.read_only.clear();
        let monthly = draft.monthly_usd.map(|usd| usd.to_string()).unwrap_or_default();
        self.hire.monthly.update(cx, |input, cx| input.set_text(monthly, window, cx));
    }

    /// "Write for me" next to Instructions.
    fn hire_write_instructions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_fox.name.read(cx).text().trim().to_string();
        let role = self.new_fox.role.read(cx).text().trim().to_string();
        let brief = self.hire.brief.read(cx).text().to_string();
        let role = if role.is_empty() { "team member".to_string() } else { role };
        let prompt = hire::instructions_prompt(if name.is_empty() { "the new bot" } else { &name }, &role, &brief);
        self.hire_ask("{who} is writing the instructions…".into(), prompt, window, cx, |this, reply, window, cx| {
            let text = reply.trim().to_string();
            if text.is_empty() {
                this.hire.error = Some("The agent wrote nothing. Try again, or write them yourself.".into());
            } else {
                this.hire.instructions.update(cx, |input, cx| input.set_text(text, window, cx));
            }
        });
    }

    /// "Suggest" next to Name: the next free name of [`NAMES`].
    fn hire_suggest_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let taken: Vec<String> = self.current_company().map(|c| c.profiles.iter().map(|f| f.name.to_lowercase()).collect()).unwrap_or_default();
        let current = self.new_fox.name.read(cx).text().to_lowercase();
        for step in 0..NAMES.len() {
            let ix = (self.hire.next_name + step) % NAMES.len();
            let name = NAMES[ix];
            if !taken.contains(&name.to_lowercase()) && name.to_lowercase() != current {
                self.hire.next_name = ix + 1;
                self.new_fox.name.update(cx, |input, cx| input.set_text(name, window, cx));
                return;
            }
        }
    }

    /// Fills the form from template `id` (None: a blank bot): its role, instructions, preset
    /// skills, the library skills it suits that are installed, the connectors it suits that the
    /// company has, and what it asks before. The brief, name, manager and face stay.
    pub(in crate::shell) fn hire_apply_template(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let template = id.and_then(loomfox_core::bots::template);
        let role = template.map(|t| t.role.clone()).unwrap_or_default();
        let instructions = template.map(|t| t.instructions.trim_end().to_string()).unwrap_or_default();
        self.new_fox.role.update(cx, |input, cx| input.set_text(role, window, cx));
        self.hire.instructions.update(cx, |input, cx| input.set_text(instructions, window, cx));
        let names: Vec<String> = library().into_iter().map(|skill| skill.name).collect();
        let have: Vec<String> =
            self.current_company().map(|c| worker::connectors(&c.path).into_iter().map(|c| c.id).collect()).unwrap_or_default();
        let hire = &mut self.hire;
        hire.template = template.map(|t| t.id.clone());
        hire.presets = template.map(|t| t.skills.iter().cloned().collect()).unwrap_or_default();
        hire.library = template.map(|t| t.library.iter().filter(|name| names.contains(name)).cloned().collect()).unwrap_or_default();
        hire.connectors = template.map(|t| t.connectors.iter().filter(|id| have.contains(id)).cloned().collect()).unwrap_or_default();
        hire.ask_before = template.map(|t| t.ask_before.clone()).unwrap_or_else(|| vec!["merge".into(), "spend".into()]);
        hire.error = None;
        cx.notify();
    }

    /// What the footer's Hire writes, beyond the shared form: checked first, so a bad budget
    /// writes nothing.
    pub(in crate::shell) fn hire_extras(&self, new: &mut fox::NewFox, cx: &Context<Self>) -> Result<Vec<String>, String> {
        let library = library();
        new.instructions = self.hire.instructions.read(cx).text().to_string();
        let soul = self.hire.soul.read(cx).text().trim().to_string();
        new.soul = if soul.is_empty() { fox::soul_starter(&new.name) } else { soul };
        new.linked_skills =
            library.iter().filter(|skill| self.hire.library.contains(&skill.name)).map(|skill| skill.path.clone()).collect();
        new.connectors = self.hire.connectors.clone();
        new.read_only = self.hire.read_only.clone();
        new.max_tasks = Some(self.hire.max_tasks);
        let agent = self.hire_agent_id();
        let spec = self.agents.spec(&agent);
        new.use_user_setup = self.hire.use_user_setup && spec.is_some_and(|spec| spec.caps.clean_settings);
        new.trust_folders = self.hire.trust_folders && spec.is_some_and(|spec| spec.caps.folder_trust != FolderTrust::None);
        new.budget_usd = dollars(&self.hire.monthly.read(cx).text())?;
        new.per_task_usd = dollars(&self.hire.per_task.read(cx).text())?;
        new.ask_before = self.hire.ask_before.clone();
        new.model = if model_typed(spec) { self.hire.model_text.read(cx).text().trim().to_string() } else { self.hire.model.clone() };
        // Connectors from the list that the company hasn't added yet: added on hire.
        let company = self.current_company().map(|c| c.path.clone()).unwrap_or_default();
        // The template's presets, written once for the company and linked (last, so a bad
        // budget above writes nothing). One someone edited stays as it is, unlinked.
        let presets: Vec<String> = self
            .hire
            .template
            .as_deref()
            .and_then(loomfox_core::bots::template)
            .map(|t| t.skills.iter().filter(|name| self.hire.presets.contains(*name)).cloned().collect())
            .unwrap_or_default();
        if !presets.is_empty() {
            let installed = loomfox_core::bots::install_presets(&company, &presets)?;
            new.linked_skills.extend(installed.paths);
        }
        let have: Vec<String> = worker::connectors(&company).into_iter().map(|c| c.id).collect();
        Ok(self.hire.connectors.iter().filter(|id| !have.contains(id)).cloned().collect())
    }

    /// The Hire page.
    pub(in crate::shell) fn hire_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let busy = self.hire.busy.is_some();
        let describe = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .rounded(px(12.0))
            .border_1()
            .border_color(gpui::rgb(0x5a4630))
            .bg(gpui::rgb(0x1a1510))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(SPARKLES).size(px(14.0)).text_color(brand::apricot()))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Describe who you need"))
                    .child(div().text_xs().text_color(theme.muted_foreground).child("AI fills in everything below")),
            )
            .child(div().h(px(72.0)).child(probed("hire-brief", self.hire.brief.clone())))
            .child(field(
                "Try:",
                None,
                div().flex().flex_wrap().gap_2().children(TRIES.iter().enumerate().map(|(ix, text)| {
                    probed(
                        format!("hire-try-{ix}"),
                        pill_chip(("hire-try", ix), *text, false, theme).on_click(cx.listener(move |this, _, window, cx| {
                            this.hire.brief.update(cx, |input, cx| input.set_text(*text, window, cx));
                        })),
                    )
                })),
                theme,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(probed(
                        "hire-generate",
                        chalk_button("hire-generate", if busy { "Working…" } else { "Generate bot" }, {
                            let this = cx.entity().downgrade();
                            move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    if this.hire.busy.is_none() {
                                        this.hire_generate(window, cx);
                                    }
                                });
                            }
                        }),
                    ))
                    .child(div().flex_1().min_w_0().text_xs().text_color(theme.muted_foreground).child(
                        self.hire.busy.clone().unwrap_or_else(|| {
                            "Picks a name, face, role, agent, skills, connectors and budget. You review every section before hiring.".into()
                        }),
                    )),
            )
            .children(self.hire.error.clone().map(|error| probed("hire-error", div().text_xs().text_color(theme.destructive).child(error))));
        let current = self.hire.template.as_deref().and_then(loomfox_core::bots::template);
        let roles = field(
            "Or start from a template",
            None,
            div()
                .flex()
                .items_center()
                .gap_3()
                .when_some(current, |this, t| {
                    this.child(super::hire_onboard::template_tile(t, 28.0))
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t.name.clone()))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(t.tagline.clone()))
                })
                .child(probed(
                    "hire-templates",
                    pill_chip("hire-templates", if current.is_some() { "Change template" } else { "Browse templates" }, false, theme)
                        .on_click(cx.listener(|this, _, window, cx| this.open_onboard(window, cx))),
                )),
            theme,
        );
        // While it generates, each section is a placeholder shaped like it; the filled form
        // then fades in where they were.
        let form: AnyElement = if busy {
            use crate::shell::atoms::waiting::placeholder;
            let shapes: [&[(f32, f32)]; 6] = [
                &[(0.2, 14.0), (1.0, 40.0), (0.48, 32.0), (0.48, 32.0)],
                &[(0.2, 14.0), (0.7, 36.0)],
                &[(0.2, 14.0), (1.0, 28.0), (1.0, 28.0), (1.0, 28.0)],
                &[(0.25, 14.0), (1.0, 28.0), (1.0, 28.0)],
                &[(0.25, 14.0), (1.0, 56.0)],
                &[(0.2, 14.0), (0.5, 32.0)],
            ];
            div()
                .flex()
                .flex_col()
                .gap_8()
                .children(shapes.iter().enumerate().map(|(ix, bars)| placeholder(&format!("hire-{ix}"), bars, 10.0, cx)))
                .into_any_element()
        } else {
            // Sections 32px apart, 12px from a heading to what it heads: a heading belongs to
            // the section under it.
            div()
                .flex()
                .flex_col()
                .gap_8()
                .child(self.hire_identity(company, theme, cx))
                .child(self.hire_agent(theme, cx))
                .child(self.hire_skills(theme, cx))
                .child(self.hire_connectors(company, theme, cx))
                .child(
                    section("First memory", None, theme)
                        .child(div().text_xs().text_color(theme.muted_foreground).child("Optional. Something it should always remember."))
                        .child(div().h(px(64.0)).child(probed("hire-memory", self.new_fox.memory.clone()))),
                )
                .child(self.hire_budget(theme, cx))
                .into_any_element()
        };
        let form = crate::shell::atoms::waiting::settled("hire", busy, form, cx);
        div()
            .flex()
            .flex_col()
            .gap_8()
            .pb_8()
            .child(describe)
            .child(roles)
            .child(form)
            .into_any_element()
    }

    fn hire_identity(&self, company: &crate::data::CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let small = |id: &'static str, text: &'static str| {
            Button::new(id, text).variant(ButtonVariant::Ghost).size(ButtonSize::Xs)
        };
        let manager = company.profile(&self.new_fox.reports_to).map(|fox| fox.name.clone()).unwrap_or_else(|| "You".into());
        let mut reports = DropdownMenu::new("hire-reports-menu", self.new_fox.reports_open)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("hire-reports", select_trigger("hire-reports", manager, theme)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.new_fox.reports_open = *open;
                cx.notify();
            }));
        let choices = std::iter::once((GOD.to_string(), "You".to_string()))
            .chain(company.profiles.iter().filter(|fox| !fox.pending).map(|fox| (fox.id.clone(), fox.name.clone())));
        for (id, name) in choices {
            let on = self.new_fox.reports_to == id;
            reports = reports.item(MenuItem::new(name).checked(on).on_select(cx.listener(move |this, _, _, cx| {
                this.new_fox.reports_open = false;
                this.new_fox.reports_to = id.clone();
                cx.notify();
            })));
        }
        let suggest = probed(
            "hire-suggest",
            small("hire-suggest", "Suggest").on_click(cx.listener(|this, _, window, cx| this.hire_suggest_name(window, cx))),
        );
        let write = probed(
            "hire-write",
            small("hire-write", "Write for me").on_click(cx.listener(|this, _, window, cx| {
                if this.hire.busy.is_none() {
                    this.hire_write_instructions(window, cx);
                }
            })),
        );
        section("Identity", None, theme)
            // Name, Role and Reports to come first, on one row of three (the grid the Agent and
            // Budget rows below keep): they're what a hire needs, and the face picker under them
            // would otherwise push them below the Hire bar at the default window size.
            .child(
                field_row(3)
                    .child(field("Name", Some(suggest.into_any_element()), probed("hire-name", self.new_fox.name.clone()), theme))
                    .child(field("Role", None, probed("hire-role", self.new_fox.role.clone()), theme))
                    .child(field("Reports to", None, reports, theme)),
            )
            .child(self.portrait_picker(&self.new_fox.portrait, |this| &mut this.new_fox.portrait, theme, cx))
            .child(
                field_row(2)
                    .child(field(
                        "Instructions · written to AGENTS.md",
                        Some(write.into_any_element()),
                        div().min_h(px(96.0)).child(probed("hire-instructions", self.hire.instructions.clone())),
                        theme,
                    ))
                    .child(field(
                        "Soul · written to SOUL.md",
                        None,
                        div().min_h(px(96.0)).child(probed("hire-soul", self.hire.soul.clone())),
                        theme,
                    )),
            )
            .into_any_element()
    }

    /// The agent the bot being hired will run: the one picked, else the default installed one.
    pub(in crate::shell) fn hire_agent_id(&self) -> String {
        self.agents.worker_agent(self.new_fox.agent.as_deref().unwrap_or_default())
    }

    fn hire_agent(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let agent = self.hire_agent_id();
        let spec = self.agents.spec(&agent).cloned();
        let recommended = self.agents.recommended().map(|spec| spec.id.clone());
        let chips = self.agents.for_workers(&agent).into_iter().enumerate().map(|(ix, choice)| {
            let id = choice.id.clone();
            let badge = recommended.as_deref() == Some(choice.id.as_str());
            probed(
                format!("hire-agent-{ix}"),
                agent_choice(("hire-agent", ix), &choice.id, &choice.name, agent == choice.id, theme)
                    .when(badge, |this| this.child(div().text_xs().text_color(brand::apricot()).child("Recommended")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.new_fox.agent = Some(id.clone());
                        this.hire.model.clear();
                        cx.notify();
                    })),
            )
        });
        let listed = models(spec.as_ref());
        let shown = listed.iter().find(|(id, _)| *id == self.hire.model).map(|(_, label)| label.to_string()).unwrap_or_default();
        let mut menu = DropdownMenu::new("hire-model-menu", self.hire.model_open)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("hire-model", select_trigger("hire-model", shown, theme)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.hire.model_open = *open;
                cx.notify();
            }));
        for (id, label) in listed {
            menu = menu.item(MenuItem::new(*label).checked(self.hire.model == *id).on_select(cx.listener(move |this, _, _, cx| {
                this.hire.model_open = false;
                this.hire.model = id.to_string();
                cx.notify();
            })));
        }
        // As on the bot page: the catalog's list, else typed in, else said plainly.
        let model_field = if !listed.is_empty() {
            menu.into_any_element()
        } else if model_typed(spec.as_ref()) {
            probed("hire-model", self.hire.model_text.clone()).into_any_element()
        } else {
            probed(
                "hire-model",
                div().h(px(32.0)).flex().items_center().text_sm().text_color(theme.muted_foreground).child("Set in the agent itself"),
            )
            .into_any_element()
        };
        let max = self.hire.max_tasks;
        let stepper = |label: &'static str, id: &'static str, delta: i32| {
            Button::new(id, label).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| {
                this.hire.max_tasks = (this.hire.max_tasks as i32 + delta).clamp(1, 8) as u32;
                cx.notify();
            }))
        };
        // As tall as the inputs beside it, so the row's controls share one centre line.
        let runs = div()
            .h(px(32.0))
            .flex()
            .items_center()
            .gap_2()
            .child(probed("hire-max-down", stepper("−", "hire-max-down", -1)))
            .child(div().w(px(20.0)).text_center().text_sm().child(max.to_string()))
            .child(probed("hire-max-up", stepper("+", "hire-max-up", 1)))
            .child(div().text_sm().text_color(theme.muted_foreground).child(if max == 1 { "task at once" } else { "tasks at once" }));
        section("Agent", None, theme)
            .child(div().flex().flex_wrap().gap_2().children(chips))
            .child(
                field_row(3)
                    .child(field("Model", None, model_field, theme))
                    .child(field("Runs at most", None, runs, theme)),
            )
            .when(spec.as_ref().is_some_and(|spec| spec.caps.clean_settings), |this| {
                this.child(user_setup_toggle(
                    "hire-user-setup",
                    self.hire.use_user_setup,
                    theme,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.hire.use_user_setup = *on;
                        cx.notify();
                    }),
                ))
            })
            .when_some(spec.as_ref().filter(|spec| spec.caps.folder_trust != FolderTrust::None), |this, spec| {
                let name = self.new_fox.name.read(cx).text().trim().to_string();
                this.child(trust_toggle(
                    "hire-trust-folders",
                    self.hire.trust_folders,
                    &name,
                    &spec.name,
                    theme,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.hire.trust_folders = *on;
                        cx.notify();
                    }),
                ))
            })
            .into_any_element()
    }

    fn hire_skills(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let library = library();
        let wanted = suggested(&self.new_fox.role.read(cx).text());
        let required = loomfox_core::agent_skill::SKILLS.iter().enumerate().map(|(ix, skill)| {
            text_row(
                initials_tile(skill.name, theme),
                div().flex().items_center().gap_2().child(div().text_sm().child(skill.name)).child(tag("required", theme)),
                "installed by Loomfox".into(),
                Switch::new(if ix == 0 { "hire-skill-cli".into() } else { SharedString::from(format!("hire-skill-req-{ix}")) }, true)
                    .disabled(true)
                    .into_any_element(),
                theme,
            )
        });
        // The template's presets: Loomfox's own skills, written for the company and linked.
        let company = self.current_company().map(|c| c.path.clone()).unwrap_or_default();
        let template = self.hire.template.as_deref().and_then(loomfox_core::bots::template);
        let presets = template.into_iter().flat_map(|t| t.skills.iter()).filter_map(|name| loomfox_core::bots::preset(name)).enumerate().map(|(ix, preset)| {
            let edited = loomfox_core::bots::preset_edited(&company, &preset.name);
            let on = self.hire.presets.contains(&preset.name) && !edited;
            let name = preset.name.clone();
            text_row(
                initials_tile(&preset.name, theme),
                div().flex().items_center().gap_2().child(div().text_sm().child(preset.name.clone())).child(tag("Loomfox preset", theme)),
                if edited {
                    "The company's copy in presets/ was edited, so it stays as it is and isn't linked.".into()
                } else {
                    preset.description.clone()
                },
                probed(
                    format!("hire-preset-{ix}"),
                    Switch::new(("hire-preset", ix), on).disabled(edited).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                        if *on {
                            this.hire.presets.insert(name.clone());
                        } else {
                            this.hire.presets.remove(&name);
                        }
                        cx.notify();
                    })),
                )
                .into_any_element(),
                theme,
            )
        });
        let preset_count = template.map(|t| t.skills.iter().filter(|name| self.hire.presets.contains(*name)).count()).unwrap_or(0);
        let rows = library.iter().filter(|skill| !loomfox_core::agent_skill::is_bundled(&skill.name)).enumerate().map(|(ix, skill)| {
            let on = self.hire.library.contains(&skill.name);
            let name = skill.name.clone();
            let title = div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_sm().child(skill.name.clone()))
                .when(
                    wanted.contains(&skill.name.as_str()) || template.is_some_and(|t| t.library.contains(&skill.name)),
                    |this| this.child(tag("suggested", theme)),
                );
            text_row(
                initials_tile(&skill.name, theme),
                title,
                if on { "linked on hire".into() } else { skill.description.clone().unwrap_or_else(|| "from skills.sh".into()) },
                probed(
                    format!("hire-skill-{ix}"),
                    Switch::new(("hire-skill", ix), on).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                        if *on {
                            this.hire.library.insert(name.clone());
                        } else {
                            this.hire.library.remove(&name);
                        }
                        cx.notify();
                    })),
                )
                .into_any_element(),
                theme,
            )
        });
        section("Skills", Some(loomfox_core::agent_skill::SKILLS.len() + preset_count + self.hire.library.len()), theme)
            .children(required)
            .children(presets)
            .children(rows)
            .when(library.is_empty(), |this| {
                this.child(div().text_xs().text_color(theme.muted_foreground).child("The skills library is empty. Skills installed with skills.sh show here."))
            })
            .into_any_element()
    }

    fn hire_connectors(&self, company: &crate::data::CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let have = worker::connectors(&company.path);
        let mut items: Vec<(String, String, String, bool)> =
            have.iter().map(|c| (c.id.clone(), c.name.clone(), worker::entry_for(c).map_or(c.catalog.clone(), |entry| entry.id.clone()), true)).collect();
        for entry in worker::catalog() {
            if !items.iter().any(|(id, ..)| *id == entry.id) {
                items.push((entry.id.clone(), entry.name.clone(), entry.id.clone(), false));
            }
        }
        let rows = items.into_iter().enumerate().map(|(ix, (id, name, catalog, added))| {
            let on = self.hire.connectors.contains(&id);
            let read_only = self.hire.read_only.contains(&id);
            let access = {
                let id = id.clone();
                Button::new(("hire-access", ix), if read_only { "Read only" } else { "Read and write" })
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(at) = this.hire.read_only.iter().position(|item| *item == id) {
                            this.hire.read_only.remove(at);
                        } else {
                            this.hire.read_only.push(id.clone());
                        }
                        cx.notify();
                    }))
            };
            let toggle = Switch::new(("hire-connector", ix), on).on_toggle(cx.listener({
                let id = id.clone();
                move |this, on: &bool, _, cx| {
                    this.hire.connectors.retain(|item| *item != id);
                    if *on {
                        this.hire.connectors.push(id.clone());
                    }
                    cx.notify();
                }
            }));
            text_row(
                crate::shell::atoms::logos::connector_mark(&catalog, &name, 28.0).into_any_element(),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(name))
                    .when(!added, |this| this.child(tag("adds to the company on hire", theme))),
                if added { "in this company".into() } else { "from the connectors list".into() },
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(on, |this| this.child(probed(format!("hire-access-{ix}"), access)))
                    .child(probed(format!("hire-connector-{ix}"), toggle))
                    .into_any_element(),
                theme,
            )
        });
        section("Connectors", Some(self.hire.connectors.len()), theme)
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Started with each of its sessions. Access is asked of the bot, not enforced by the server.",
            ))
            .children(rows)
            .into_any_element()
    }

    fn hire_budget(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let chips = ASK_BEFORE.iter().enumerate().map(|(ix, (key, label))| {
            let on = self.hire.ask_before.iter().any(|item| item == key);
            probed(
                format!("hire-ask-{ix}"),
                pill_chip(("hire-ask", ix), *label, on, theme).on_click(cx.listener(move |this, _, _, cx| {
                    this.hire.ask_before.retain(|item| item != key);
                    if !on {
                        this.hire.ask_before.push(key.to_string());
                    }
                    cx.notify();
                })),
            )
        });
        section("Budget and approvals", None, theme)
            .child(
                field_row(3)
                    .child(field("Monthly budget ($)", None, probed("hire-monthly", self.hire.monthly.clone()), theme))
                    .child(field("Per task limit ($)", None, probed("hire-per-task", self.hire.per_task.clone()), theme)),
            )
            .child(field("Ask before", None, div().flex().flex_wrap().gap_2().children(chips), theme))
            .into_any_element()
    }

    /// The sticky footer: what is being hired, Cancel, and Hire {name} ⌘↵. Its row is the page's
    /// column, so the summary starts where the form starts and Hire ends where it ends.
    pub(in crate::shell) fn hire_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let name = self.new_fox.name.read(cx).text().trim().to_string();
        let shown = if name.is_empty() { "the bot".to_string() } else { name.clone() };
        let team = if self.new_fox.reports_to == GOD {
            "your team".to_string()
        } else {
            company.profile(&self.new_fox.reports_to).map(|fox| format!("{}'s team", fox.name)).unwrap_or_else(|| "your team".into())
        };
        let agent = self.agent_label(&self.hire_agent_id());
        // As many as the Skills list shows: Loomfox's own, then the ones linked from the library.
        let presets = self
            .hire
            .template
            .as_deref()
            .and_then(loomfox_core::bots::template)
            .map(|t| t.skills.iter().filter(|name| self.hire.presets.contains(*name)).count())
            .unwrap_or(0);
        let skills = loomfox_core::agent_skill::SKILLS.len() + presets + self.hire.library.len();
        let connectors = self.hire.connectors.len();
        let mut summary = format!(
            "{shown} joins {team} · {agent} · {skills} skill{} · {connectors} connector{}",
            if skills == 1 { "" } else { "s" },
            if connectors == 1 { "" } else { "s" },
        );
        if let Ok(Some(usd)) = dollars(&self.hire.monthly.read(cx).text()) {
            summary.push_str(&format!(" · ${usd} a month"));
        }
        let busy = self.new_fox.busy;
        let label = if busy { "Hiring…".to_string() } else { format!("Hire {}", if name.is_empty() { "bot" } else { &name }) };
        div()
            .flex_none()
            .border_t_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(
                div()
                    .w_full()
                    .max_w(px(HIRE_COLUMN))
                    .mx_auto()
                    .flex()
                    .items_center()
                    .gap_6()
                    .px_8()
                    .py_3()
                    .child(
                        // Takes only the width the buttons leave (min 0, clipped), so it wraps
                        // rather than running under them; the budget at its end is part of the check.
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(probed(
                                format!("hire-footer-skills-{skills}"),
                                div().w_full().text_sm().text_color(theme.muted_foreground).child(summary),
                            ))
                            .children(self.new_fox.error.clone().map(|error| {
                                probed("hire-footer-error", div().text_xs().text_color(theme.destructive).child(error))
                            })),
                    )
                    .child(
                        // The buttons never shrink: the summary gives way to them.
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(probed(
                                "hire-cancel",
                                Button::new("hire-cancel", "Cancel").variant(ButtonVariant::Ghost).on_click(
                                    cx.listener(|this, _, _, cx| this.close_settings(cx)),
                                ),
                            ))
                            .child(probed(
                                "hire-save",
                                pill_button("hire-save", label, !busy, {
                                    let this = cx.entity().downgrade();
                                    move |_, window, cx| {
                                        let _ = this.update(cx, |this, cx| this.create_new_fox(window, cx));
                                    }
                                })
                                .when(busy, |this| this.opacity(0.6).cursor_default()),
                            )),
                    ),
            )
            .into_any_element()
    }
}

/// "Use my Claude Code setup" with what off means under it; for the Hire page and the bot page.
pub(in crate::shell) fn user_setup_toggle(
    probe: &'static str,
    on: bool,
    theme: &Theme,
    toggle: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(probed(probe, Switch::new(probe, on).on_toggle(toggle)))
                .child(div().text_sm().child("Use my Claude Code setup")),
        )
        // Under the label, not the switch: the switch's 32px and the 8px gap.
        .child(
            div()
                .pl(px(40.0))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Off: your Claude Code plugins, hooks and MCP servers aren't loaded."),
        )
        .into_any_element()
}

/// "Let Mira's agent (Claude Code) work in this company's channel folders and in your DMs with Mira": your OK, given at
/// hire, for what its agent would otherwise ask in a prompt nobody answers.
pub(in crate::shell) fn trust_toggle(
    probe: &'static str,
    on: bool,
    bot: &str,
    agent: &str,
    theme: &Theme,
    toggle: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let whose = if bot.is_empty() { "this bot's".to_string() } else { format!("{bot}'s") };
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(probed(probe, Switch::new(probe, on).on_toggle(toggle)))
                .child(div().text_sm().child(format!("Let {whose} agent ({agent}) work in this company's channel folders and in your DMs with {}", if bot.is_empty() { "it" } else { bot }))),
        )
        .child(
            div()
                .pl(px(40.0))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("Off: {agent} asks to trust a channel's folder, or its DM folder, the first time, and the bot waits for your OK.")),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_are_whole_dollars_or_none() {
        assert_eq!(dollars(""), Ok(None));
        assert_eq!(dollars("$20"), Ok(Some(20)));
        assert_eq!(dollars("19.6"), Ok(Some(20)));
        assert!(dollars("lots").is_err());
        assert!(dollars("-5").is_err());
    }
}
