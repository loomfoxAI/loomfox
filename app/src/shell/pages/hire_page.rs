//! Hire a bot: the form behind the two steps ([`super::hire_onboard`]). "Describe who you need"
//! asks the company's CEO bot (else the default agent) for a draft that fills every field; a
//! template fills them from the bots list; "Suggest" and "Write for me" fill one field. Nothing is
//! written until Hire is pressed, and the whole bot is then written at once ([`fox::create_fox`]).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{AnyElement, App, Context, Entity, SharedString, Window, div, prelude::*, px};
use loomfox_agents::catalog::AgentSpec;
use loomfox_core::agents::FolderTrust;
use loomfox_core::fox;
use loomfox_core::hire::{self, Draft, Offer};
use loomfox_core::skills::{self, LevelSkill};
use loomfox_core::worker::{self, ASK_BEFORE};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::organisms::worker_settings::{
    agent_choice, field, field_row, initials_tile, model_typed, models, pill_chip, section, select_trigger, suggested, tag, text_row,
};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::Side;
use crate::ui::switch::Switch;
use crate::ui::textarea::Textarea;

/// How long a draft may take.
pub(in crate::shell) const DRAFT_TIMEOUT: Duration = Duration::from_secs(120);

/// Briefs offered under "Try:", by key.
pub(in crate::shell) const TRIES: [&str; 3] = ["hire.try_docs", "hire.try_backend", "hire.try_research"];

/// Names "Suggest another name" offers, in order, skipping taken ones.
pub(in crate::shell) const NAMES: [&str; 16] =
    ["Fern", "Juniper", "Wren", "Ash", "Hazel", "Rowan", "Sage", "Bram", "Ivy", "Linden", "Moss", "Quill", "Reed", "Sorrel", "Tansy", "Yarrow"];

/// Hire's state beyond the shared New bot form (`Shell::new_fox`).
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
    /// What you allow this hire on your machine: asked again on every hire, never carried over.
    pub grants: Grants,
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
    /// The template the form was filled from, by id.
    pub template: Option<String>,
    /// Its preset skills to link (all of them unless turned off).
    pub presets: BTreeSet<String>,
    /// What's your goal? and Make it yours, over the page.
    pub onboard: super::hire_onboard::OnboardUi,
}

/// What a hire is allowed on your machine, given on Hire's form. Both start off on every hire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Grants {
    /// "Use my Claude Code setup" (off: a clean session).
    pub use_user_setup: bool,
    /// You let its agent work in this company's channel folders and your DMs with it: given
    /// here, once, so a channel post never meets the agent's trust prompt
    /// ([`loomfox_core::folder_trust`]).
    pub trust_folders: bool,
}

/// Connectors a draft picks start read only: write access is yours to give, never the agent's.
pub(in crate::shell) fn drafted_read_only(connectors: &[String]) -> Vec<String> {
    connectors.to_vec()
}

impl HireUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            brief: cx.new(|cx| Textarea::new(cx).placeholder(t!("hire.brief_placeholder"))),
            instructions: cx.new(|cx| Textarea::new(cx).placeholder(t!("hire.instructions_placeholder"))),
            soul: cx.new(|cx| Textarea::new(cx).placeholder(t!("hire.soul_placeholder"))),
            monthly: cx.new(|cx| TextInput::new(cx).placeholder(t!("hire.no_limit"))),
            per_task: cx.new(|cx| TextInput::new(cx).placeholder(t!("hire.no_limit"))),
            model_text: cx.new(|cx| TextInput::new(cx).placeholder(t!("hire.model_default"))),
            library: BTreeSet::new(),
            connectors: Vec::new(),
            read_only: Vec::new(),
            ask_before: Vec::new(),
            max_tasks: 1,
            grants: Grants::default(),
            model: String::new(),
            model_open: false,
            run: 0,
            busy: None,
            error: None,
            next_name: 0,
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
        _ => Err(t!("hire.not_dollars", text = text).into_owned()),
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
    /// A bot that runs on Ollama, on its own agent: the call goes there, on its tag.
    pub ollama: Option<loomfox_core::ollama::Run>,
}

impl Shell {
    /// Opens Hire a bot on What's your goal?, reporting to `reports_to` (else you).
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
        // Consent is per hire: the last hire's grants never carry over.
        hire.grants = Grants::default();
        hire.max_tasks = 1;
        hire.model.clear();
        for input in [&hire.brief, &hire.instructions, &hire.soul, &hire.monthly, &hire.per_task, &hire.model_text] {
            input.update(cx, |input, cx| input.set_text("", window, cx));
        }
        // Hire opens over the page you're on and closes back to it.
        self.new_fox.open = true;
        // Every hire is the two steps: a goal, then a face. With no templates the list is
        // Start from scratch alone.
        self.open_onboard(window, cx);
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
            ollama: None,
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
        let (model, ollama) = writer_model(company, &fox.id, own, spec.caps)?;
        Ok(Writer {
            who: fox.name.clone(),
            caps: spec.caps,
            command: spec.command.clone(),
            model,
            effort: String::new(),
            // Who it is first, then how it works: the same order its sessions get.
            system: worker::settings(company, &fox.id)
                .map(|s| worker::system_prompt(&s.soul, &s.instructions, &[], &[], ""))
                .unwrap_or_default(),
            ollama,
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
        let call = hire::one_shot_call_on(writer.caps, writer.ollama.as_ref(), &writer.model, &writer.effort, &writer.system, &prompt, reading.as_ref().map(|read| read.dir()), &scratch)?;
        let command = writer.command.clone();
        let task = cx.background_executor().spawn(async move {
            // Held until the call ends, even when it is dropped: then the copies go.
            let _reading = reading;
            // A test never runs an agent of the machine's.
            if cfg!(test) {
                return Err("no agent runs in a test".into());
            }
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
        self.hire.busy = Some(busy.replace("%{who}", &who));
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
    pub(in crate::shell) fn hire_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let brief = self.hire.brief.read(cx).text().trim().to_string();
        if brief.is_empty() {
            self.hire.error = Some(t!("hire.describe_first").into_owned());
            cx.notify();
            return;
        }
        let offer = self.hire_offer();
        let prompt = hire::draft_prompt(&brief, &offer);
        self.hire_ask(t!("hire.drafting").into_owned(), prompt, window, cx, move |this, reply, window, cx| {
            match hire::parse_draft(&reply, &offer) {
                // The draft is the whole bot: it lands on Make it yours, filled in.
                Ok(draft) => {
                    this.hire_apply(draft, window, cx);
                    this.onboard_drafted(window, cx);
                },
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
        self.hire.read_only = drafted_read_only(&draft.connectors);
        self.hire.connectors = draft.connectors;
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
        self.hire_ask(t!("hire.writing").into_owned(), prompt, window, cx, |this, reply, window, cx| {
            let text = reply.trim().to_string();
            if text.is_empty() {
                this.hire.error = Some(t!("hire.wrote_nothing").into_owned());
            } else {
                this.hire.instructions.update(cx, |input, cx| input.set_text(text, window, cx));
            }
        });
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

    /// What Hire writes, beyond the shared form: checked first, so a bad budget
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
        new.use_user_setup = self.hire.grants.use_user_setup && spec.is_some_and(|spec| spec.caps.clean_settings);
        new.trust_folders = self.hire.grants.trust_folders && spec.is_some_and(|spec| spec.caps.folder_trust != FolderTrust::None);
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

    /// "Customize everything" on Make it yours: the rarely changed settings, compact, scrolling
    /// inside the card: how it works and who it is, its agent, skills, connectors, first memory
    /// and budget.
    pub(in crate::shell) fn hire_more(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let small = |id: &'static str, text: String| Button::new(id, text).variant(ButtonVariant::Ghost).size(ButtonSize::Xs);
        let write = probed(
            "hire-write",
            small("hire-write", t!("hire.write_for_me").into_owned()).on_click(cx.listener(|this, _, window, cx| {
                if this.hire.busy.is_none() {
                    this.hire_write_instructions(window, cx);
                }
            })),
        );
        let work = section(&t!("hire.how_it_works"), None, theme)
            .child(field(
                t!("hire.instructions"),
                Some(write.into_any_element()),
                div().min_h(px(96.0)).child(probed("hire-instructions", self.hire.instructions.clone())),
                theme,
            ))
            .child(field(t!("hire.soul"), None, div().min_h(px(72.0)).child(probed("hire-soul", self.hire.soul.clone())), theme))
            .children(self.hire.busy.clone().map(|busy| div().text_xs().text_color(theme.muted_foreground).child(busy)))
            .children(self.hire.error.clone().map(|error| probed("hire-error", div().text_xs().text_color(theme.destructive).child(error))));
        let memory = section(&t!("hire.first_memory"), None, theme)
            .child(div().text_xs().text_color(theme.muted_foreground).child(t!("hire.first_memory_line")))
            .child(div().h(px(64.0)).child(probed("hire-memory", self.new_fox.memory.clone())));
        div()
            .id("hire-more")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pr_1()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .pb_2()
                    .child(work)
                    .child(self.hire_agent(theme, cx))
                    .child(self.hire_skills(theme, cx))
                    .child(self.hire_connectors(company, theme, cx))
                    .child(memory)
                    .child(self.hire_budget(theme, cx)),
            )
            .into_any_element()
    }

    /// Its connectors as they will be given, for Make it yours: "GitHub (read only), Linear (read
    /// and write, new to the company)". None when it gets none.
    pub(in crate::shell) fn hire_connector_line(&self) -> Option<String> {
        if self.hire.connectors.is_empty() {
            return None;
        }
        let company = self.current_company().map(|c| c.path.clone()).unwrap_or_default();
        let have = worker::connectors(&company);
        let catalog = worker::catalog();
        let items: Vec<String> = self
            .hire
            .connectors
            .iter()
            .map(|id| {
                let added = have.iter().find(|c| c.id == *id);
                let name = added.map(|c| c.name.clone()).or_else(|| catalog.iter().find(|e| e.id == *id).map(|e| e.name.clone())).unwrap_or_else(|| id.clone());
                let access = if self.hire.read_only.contains(id) { t!("hire.read_only") } else { t!("hire.read_write") }.to_lowercase();
                if added.is_some() {
                    t!("hire.connector_item", name = name, access = access).into_owned()
                } else {
                    t!("hire.connector_item_new", name = name, access = access).into_owned()
                }
            })
            .collect();
        Some(t!("hire.connector_line", list = items.join(", ")).into_owned())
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
                    .when(badge, |this| this.child(div().text_xs().text_color(brand::apricot()).child(t!("hire.recommended"))))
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
                div().h(px(32.0)).flex().items_center().text_sm().text_color(theme.muted_foreground).child(t!("hire.model_in_agent")),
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
            .child(div().text_sm().text_color(theme.muted_foreground).child(if max == 1 { t!("hire.task_at_once") } else { t!("hire.tasks_at_once") }));
        section(&t!("hire.agent"), None, theme)
            .child(div().flex().flex_wrap().gap_2().children(chips))
            .child(
                field_row(2)
                    .child(field(t!("hire.model"), None, model_field, theme))
                    .child(field(t!("hire.runs_at_most"), None, runs, theme)),
            )
            .when(spec.as_ref().is_some_and(|spec| spec.caps.clean_settings), |this| {
                this.child(user_setup_toggle(
                    "hire-user-setup",
                    self.hire.grants.use_user_setup,
                    theme,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.hire.grants.use_user_setup = *on;
                        cx.notify();
                    }),
                ))
            })
            .when_some(spec.as_ref().filter(|spec| spec.caps.folder_trust != FolderTrust::None), |this, spec| {
                let name = self.new_fox.name.read(cx).text().trim().to_string();
                this.child(trust_toggle(
                    "hire-trust-folders",
                    self.hire.grants.trust_folders,
                    &name,
                    &spec.name,
                    theme,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.hire.grants.trust_folders = *on;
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
                div().flex().items_center().gap_2().child(div().text_sm().child(skill.name)).child(tag(t!("hire.required"), theme)),
                t!("hire.installed_by_loomfox").into_owned(),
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
                div().flex().items_center().gap_2().child(div().text_sm().child(preset.name.clone())).child(tag(t!("hire.loomfox_preset"), theme)),
                if edited {
                    t!("hire.preset_edited").into_owned()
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
                    |this| this.child(tag(t!("hire.suggested"), theme)),
                );
            text_row(
                initials_tile(&skill.name, theme),
                title,
                if on { t!("hire.linked_on_hire").into_owned() } else { skill.description.clone().unwrap_or_else(|| t!("hire.from_skills_sh").into_owned()) },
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
        section(&t!("hire.skills"), Some(loomfox_core::agent_skill::SKILLS.len() + preset_count + self.hire.library.len()), theme)
            .children(required)
            .children(presets)
            .children(rows)
            .when(library.is_empty(), |this| {
                this.child(div().text_xs().text_color(theme.muted_foreground).child(t!("hire.library_empty")))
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
                Button::new(("hire-access", ix), if read_only { t!("hire.read_only") } else { t!("hire.read_write") })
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
                    .when(!added, |this| this.child(tag(t!("hire.adds_on_hire"), theme))),
                if added { t!("hire.in_company").into_owned() } else { t!("hire.from_list").into_owned() },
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
        section(&t!("hire.connectors"), Some(self.hire.connectors.len()), theme)
            .child(div().text_xs().text_color(theme.muted_foreground).child(t!("hire.connectors_line")))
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
        section(&t!("hire.budget"), None, theme)
            .child(
                field_row(2)
                    .child(field(t!("hire.monthly"), None, probed("hire-monthly", self.hire.monthly.clone()), theme))
                    .child(field(t!("hire.per_task"), None, probed("hire-per-task", self.hire.per_task.clone()), theme)),
            )
            .child(field(t!("hire.ask_before"), None, div().flex().flex_wrap().gap_2().children(chips), theme))
            .into_any_element()
    }
}

/// "Use my Claude Code setup" with what off means under it; for Hire and the bot page.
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
                .child(div().flex_none().child(probed(probe, Switch::new(probe, on).on_toggle(toggle))))
                // A long label wraps beside the switch instead of running past the card.
                .child(div().flex_1().min_w_0().text_sm().child(t!("hire.user_setup"))),
        )
        // Under the label, not the switch: the switch's 32px and the 8px gap.
        .child(
            div()
                .pl(px(40.0))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t!("hire.user_setup_off")),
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
    let named = if bot.is_empty() { t!("hire.this_bot").into_owned() } else { bot.to_string() };
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_none().child(probed(probe, Switch::new(probe, on).on_toggle(toggle))))
                // A long label wraps beside the switch instead of running past the card.
                .child(div().flex_1().min_w_0().text_sm().child(t!("hire.trust", bot = named, agent = agent))),
        )
        .child(
            div()
                .pl(px(40.0))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t!("hire.trust_off", agent = agent)),
        )
        .into_any_element()
}

/// The model a writer as bot `id` asks for with agent `caps` (`own`: the bot's own agent), and
/// its run on Ollama. A bot on Ollama writes there on any agent that can run there, its own or
/// one a DM picked, with its tag; one whose run can't be made writes nothing. An agent with no
/// Ollama option (Gemini) a DM picked runs on its own cloud with its own default model.
pub(in crate::shell) fn writer_model(company: &std::path::Path, id: &str, own: bool, caps: &'static loomfox_core::agents::Caps) -> Result<(String, Option<loomfox_core::ollama::Run>), String> {
    let ollama = loomfox_core::ollama::run_for(company, id, caps)?;
    let model = match &ollama {
        Some(run) => run.model.clone(),
        None if own => worker::model(company, id),
        None => String::new(),
    };
    Ok((model, ollama))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bot on Ollama writes on Ollama through any agent that can run there, not only its own;
    /// one whose `runs_on` can't be read writes nothing; Gemini, picked for a DM, keeps its own
    /// model on its own cloud.
    #[test]
    fn a_bot_on_ollama_writes_on_ollama_through_any_agent_that_can() {
        use loomfox_core::agents::{CLAUDE, CODEX, GEMINI};
        use loomfox_core::ollama::{DEFAULT_HOST, RunsOn};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("globes/g/companies/acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        let new = loomfox_core::fox::NewFox { name: "fern".into(), role: "dev".into(), model: "qwen3:8b".into(), ..Default::default() };
        loomfox_core::fox::create_fox(&company, &new).unwrap();
        loomfox_core::worker::set_runs_on(&company, "fern", RunsOn::Ollama).unwrap();
        // fern's own agent is Claude Code; Codex is picked for this DM.
        let (model, run) = writer_model(&company, "fern", false, &CODEX).unwrap();
        let run = run.expect("Codex can run on Ollama");
        assert_eq!((model.as_str(), run.host.as_str()), ("qwen3:8b", DEFAULT_HOST));
        let call = hire::one_shot_call_on(&CODEX, Some(&run), &model, "", "", "hi", None, &dir.path().join("s")).unwrap();
        assert!(call.args.iter().any(|arg| arg.contains("model_providers.loomfox_ollama=")) && call.args.contains(&"--model=qwen3:8b".to_string()), "{:?}", call.args);
        let (_, own) = writer_model(&company, "fern", true, &CLAUDE).unwrap();
        let call = hire::one_shot_call_on(&CLAUDE, own.as_ref(), "qwen3:8b", "", "", "hi", None, &dir.path().join("s")).unwrap();
        assert!(call.env.iter().any(|(key, value)| key == "ANTHROPIC_BASE_URL" && value == DEFAULT_HOST), "{:?}", call.env);
        // Gemini, picked by you: its own cloud, its own default, never the tag.
        assert_eq!(writer_model(&company, "fern", false, &GEMINI).unwrap(), (String::new(), None));
        // A runs_on that can't be read: nothing is written, on any agent that could run there.
        let fox = company.join("foxes/fern/fox.toml");
        let text = std::fs::read_to_string(&fox).unwrap().replace("runs_on = \"ollama\"", "runs_on = 3");
        std::fs::write(&fox, text).unwrap();
        assert!(writer_model(&company, "fern", false, &CODEX).is_err());
        assert!(writer_model(&company, "fern", true, &CLAUDE).is_err());
    }

    #[test]
    fn a_new_hire_grants_nothing() {
        assert_eq!(Grants::default(), Grants { use_user_setup: false, trust_folders: false });
    }

    #[test]
    fn drafted_connectors_start_read_only() {
        let picked = vec!["gh".to_string(), "slack".to_string()];
        assert_eq!(drafted_read_only(&picked), picked);
        assert!(drafted_read_only(&[]).is_empty());
    }

    #[test]
    fn budgets_are_whole_dollars_or_none() {
        assert_eq!(dollars(""), Ok(None));
        assert_eq!(dollars("$20"), Ok(Some(20)));
        assert_eq!(dollars("19.6"), Ok(Some(20)));
        assert!(dollars("lots").is_err());
        assert!(dollars("-5").is_err());
    }
}
