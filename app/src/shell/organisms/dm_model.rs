//! The model and effort pills in a DM's composer, after hyuskui's Model Selector: each is a 32px
//! outlined pill with its value and a chevron that opens a menu of radio items. In a task's chat
//! and a reply the models and efforts are the bot's own agent's (`loomfox_core::agents::Caps`).
//! A DM's pill reads "Codex · Default" and its menu groups the models under each agent that can
//! answer a DM (Claude Code, Codex): one not installed is greyed, never chosen. A choice is that
//! DM's for its next turn and leaves the bot's saved agent and model alone unless "Use for Mira
//! from now on" (in a DM) or "Make default" (elsewhere) is used.

use gpui::{AnyElement, Context, IntoElement, SharedString, px};
use loomfox_core::agents::Caps;
use loomfox_core::worker;
use loomfox_core::workflow_chat::WrittenBy;

use crate::data::FoxView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::ui_state::OtherAgent;
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Side;

pub(in crate::shell) use crate::ui_state::DmPick as Pick;

/// Which pill's menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Menu {
    Agent,
    Model,
    Effort,
}

/// The models to offer as (value, label): the agent's own list, else only its default (plus the
/// model the bot is saved with, when the list doesn't have it). Empty when the agent can't be
/// given a model.
pub(in crate::shell) fn model_choices(caps: &Caps, saved: &str) -> Vec<(String, String)> {
    if caps.model_flag.is_none() {
        return Vec::new();
    }
    let mut choices: Vec<(String, String)> = if caps.models.is_empty() {
        vec![(String::new(), t!("dm.default").into_owned())]
    } else {
        caps.models.iter().map(|(value, label)| (value.to_string(), label.to_string())).collect()
    };
    if !saved.is_empty() && !choices.iter().any(|(value, _)| value == saved) {
        choices.push((saved.to_string(), saved.to_string()));
    }
    choices
}

/// The effort levels to offer as (value, label), the agent's own default first. Empty when the
/// agent has no effort setting.
pub(in crate::shell) fn effort_choices(caps: &Caps) -> Vec<(String, String)> {
    if matches!(caps.effort, loomfox_core::agents::Effort::None) || caps.efforts.is_empty() {
        return Vec::new();
    }
    std::iter::once((String::new(), t!("dm.default").to_string()))
        .chain(caps.efforts.iter().map(|level| (level.to_string(), capitalised(level))))
        .collect()
}

fn capitalised(word: &str) -> String {
    if let "minimal" | "low" | "medium" | "high" | "xhigh" | "max" = word {
        let key = format!("dm.effort_{word}");
        return t!(&key).into_owned();
    }
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Puts `pick`'s model and effort on `spec`'s command line, after the bot's own (the agent takes
/// the last): a run woken by a message in a task's chat or a reply starts with what was chosen.
pub(in crate::shell) fn apply_pick(spec: &mut loomfox_agents::catalog::AgentSpec, pick: &Pick) {
    // A model that could read as a flag is never put on the line ([`loomfox_core::hire::check_model`]).
    let model = pick.model.as_deref().filter(|model| !model.is_empty() && loomfox_core::hire::check_model(model).is_ok());
    if let (Some(flag), Some(model)) = (spec.caps.model_flag, model) {
        spec.args.extend([flag.to_string(), model.to_string()]);
    }
    spec.args.extend(loomfox_core::hire::effort_args(spec.caps, pick.effort.as_deref().unwrap_or_default()));
}

/// The tag a bot on Ollama runs (`caps`: its own agent's), the one model its pills offer; None
/// on the cloud.
pub(in crate::shell) fn ollama_tag(company: &std::path::Path, fox: &str, caps: &Caps) -> Option<String> {
    loomfox_core::ollama::run_for(company, fox, caps).ok().flatten().map(|run| run.model)
}

/// The model the next turn runs with: this DM's choice, else the bot's saved one.
pub(in crate::shell) fn effective_model(saved: &str, pick: &Pick) -> String {
    pick.model.clone().unwrap_or_else(|| saved.to_string())
}

/// What a DM's next turn runs on: an agent id, its model and effort (`""`: the agent's own).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct DmChoice {
    pub agent: String,
    pub model: String,
    pub effort: String,
}

/// The DM's choice: another agent when one was picked there, else the bot's own agent (`own`)
/// with the model and effort its boxes share (`saved`: the bot's model).
pub(in crate::shell) fn dm_choice(own: &str, saved: &str, pick: &Pick) -> DmChoice {
    match pick.other.as_ref().filter(|other| other.agent != own) {
        Some(other) => DmChoice { agent: other.agent.clone(), model: other.model.clone(), effort: other.effort.clone() },
        None => DmChoice { agent: own.to_string(), model: effective_model(saved, pick), effort: pick.effort.clone().unwrap_or_default() },
    }
}

/// Model `model` of `agent`, chosen in the DM. The bot's own agent's model is the one its task
/// chat and replies share; another agent's is the DM's alone, starting at that agent's default
/// effort (a level one agent takes may mean nothing to another).
fn choose_in_dm(pick: &mut Pick, own: &str, agent: &str, model: String) {
    if agent == own {
        pick.other = None;
        pick.model = Some(model);
        return;
    }
    let effort = pick.other.as_ref().filter(|other| other.agent == agent).map(|other| other.effort.clone()).unwrap_or_default();
    pick.other = Some(OtherAgent { agent: agent.to_string(), model, effort });
}

/// Agent `agent`, chosen in the DM's Agent pill: its default model and effort to start with,
/// or, back on the bot's own agent, the model and effort its boxes share.
fn choose_agent_in_dm(pick: &mut Pick, own: &str, agent: &str) {
    if agent == own {
        pick.other = None;
    } else if pick.other.as_ref().is_none_or(|other| other.agent != agent) {
        pick.other = Some(OtherAgent { agent: agent.to_string(), ..OtherAgent::default() });
    }
}

/// A held file's note for agent `name`: why it can't open `file`, or None.
fn file_note(caps: &Caps, name: &str, file: &std::path::Path) -> Option<String> {
    loomfox_core::hire::cant_read(caps, file).map(|why| format!("{name} {why}"))
}

/// Effort `effort`, chosen in the DM, for the agent it is on.
fn choose_effort_in_dm(pick: &mut Pick, own: &str, effort: String) {
    match pick.other.as_mut().filter(|other| other.agent != own) {
        Some(other) => other.effort = effort,
        None => pick.effort = Some(effort),
    }
}

/// "Use for Mira from now on": the agent and model this DM is using become the bot's own (its
/// tasks start with them), and the DM's choice is dropped, being the bot's now. On its own agent
/// it is "Make default".
fn use_from_now_on(company: &std::path::Path, fox: &str, own: &str, pick: &mut Pick) -> Result<(), String> {
    let choice = dm_choice(own, &worker::model(company, fox), pick);
    if choice.agent == own {
        return make_default(company, fox, pick);
    }
    // The agent first, then its model, as the bot page saves them.
    worker::set_agent(company, fox, &choice.agent)?;
    worker::set_model(company, fox, &choice.model)?;
    pick.other = None;
    pick.model = None;
    pick.effort = (!choice.effort.is_empty()).then_some(choice.effort);
    Ok(())
}

/// Why an agent in the DM's menu can't be chosen: not on this machine.
pub(in crate::shell) const NOT_INSTALLED: &str = "Not installed";
/// Why an installed agent can't be chosen: it has no one-shot mode, which a DM answer is.
/// The reason on an agent whose print mode can't be held to a DM's limits ([`loomfox_core::agents::OneShot::Unconfined`]).
pub(in crate::shell) const NOT_SAFE: &str = "Can't answer DMs safely";
pub(in crate::shell) const NO_DMS: &str = "Can't answer DMs";

/// A reason above ([`NOT_INSTALLED`], …) as the menu shows it, in the app's language.
fn why_word(why: &str) -> String {
    match why {
        NOT_INSTALLED => t!("dm.why_not_installed").into_owned(),
        NOT_SAFE => t!("dm.why_not_safe").into_owned(),
        NO_DMS => t!("dm.why_no_dms").into_owned(),
        other => other.to_string(),
    }
}

/// An agent in the DM's menu: its id, name and capabilities, and why it can't be chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct AgentRow {
    pub id: String,
    pub name: String,
    pub caps: &'static Caps,
    pub why: Option<&'static str>,
}

/// The agents a DM may pick, in catalog order: every agent that answers one-shot calls, greyed
/// when it isn't installed; an installed one that can't, greyed; the bot's own always. Modes of
/// another agent (Claude Agent Teams) and Devin cloud fold away. `installed`: None while
/// detection hasn't finished (nothing is greyed for it then).
pub(in crate::shell) fn agent_rows(specs: &[loomfox_agents::catalog::AgentSpec], installed: impl Fn(&loomfox_agents::catalog::AgentSpec) -> Option<bool>, own: &str) -> Vec<AgentRow> {
    specs
        .iter()
        .filter_map(|spec| {
            let mine = spec.id == own;
            if !mine && (!spec.enabled || spec.variant_of.is_some() || spec.id == loomfox_agents::catalog::DEVIN_CLOUD) {
                return None;
            }
            let answers = spec.caps.one_shot.answers();
            let found = installed(spec);
            // An agent that can't answer a DM shows only when it is here (or the bot's own).
            if !answers && !mine && found != Some(true) {
                return None;
            }
            let why = match found {
                Some(false) => Some(NOT_INSTALLED),
                _ if spec.caps.one_shot == loomfox_core::agents::OneShot::Unconfined => Some(NOT_SAFE),
                _ if !answers => Some(NO_DMS),
                _ => None,
            };
            Some(AgentRow { id: spec.id.clone(), name: spec.name.clone(), caps: spec.caps, why })
        })
        .collect()
}

/// The models a DM lists under an agent: [`model_choices`] (with the bot's saved model on its
/// own agent), or only its default when it can't be given one.
pub(in crate::shell) fn dm_models(caps: &Caps, saved: &str) -> Vec<(String, String)> {
    let choices = model_choices(caps, saved);
    if choices.is_empty() { vec![(String::new(), t!("dm.default").into_owned())] } else { choices }
}

/// `choices` and then the `known` models they don't have yet, each named as it is: an agent
/// with no list of its own (Codex) still offers the models its setup names. None when the agent
/// can't be given a model.
pub(in crate::shell) fn with_known(mut choices: Vec<(String, String)>, known: &[String]) -> Vec<(String, String)> {
    if choices.is_empty() {
        return choices;
    }
    for model in known {
        if !choices.iter().any(|(value, _)| value == model) {
            choices.push((model.clone(), model.clone()));
        }
    }
    choices
}

/// "Default", or the model's label from its agent's list.
pub(in crate::shell) fn model_words(caps: &Caps, model: &str) -> String {
    if model.is_empty() { t!("dm.default").into_owned() } else { label_of(&dm_models(caps, model), model) }
}

/// Remembers an edit to the choice of conversation `key`.
fn remember(picks: &mut std::collections::BTreeMap<String, Pick>, key: &str, edit: impl FnOnce(&mut Pick)) {
    edit(picks.entry(key.to_string()).or_default());
}

/// "Make default": the model this DM is using becomes the bot's own, and the choice is dropped.
fn make_default(company: &std::path::Path, fox: &str, pick: &mut Pick) -> Result<(), String> {
    let model = effective_model(&worker::model(company, fox), pick);
    worker::set_model(company, fox, &model)?;
    pick.model = None;
    Ok(())
}

fn label_of(choices: &[(String, String)], value: &str) -> String {
    choices.iter().find(|(choice, _)| choice == value).map(|(_, label)| label.clone()).unwrap_or_else(|| value.to_string())
}

impl Shell {
    /// What `fox`'s next turn was asked to use, in any box that talks to it (its DM, a task's
    /// chat, a reply): kept per company and bot.
    pub(in crate::shell) fn pick_of(&self, fox: &str) -> Pick {
        self.company_ui().dm_picks.get(fox).cloned().unwrap_or_default()
    }

    /// What this DM's next turn was asked to use.
    pub(in crate::shell) fn dm_pick(&self) -> Pick {
        self.pick_of(&self.direct.fox)
    }

    /// Models Loomfox knows for `agent` beyond its catalog list: for Codex, which publishes none,
    /// the one set in Settings › Agents and those your Codex config names (read-only).
    pub(in crate::shell) fn known_models(&self, agent: &str) -> Vec<String> {
        let Some(spec) = self.agents.spec(agent) else { return Vec::new() };
        if spec.caps.one_shot != loomfox_core::agents::OneShot::Codex {
            return Vec::new();
        }
        let mut known: Vec<String> = self.agents.file.entry(agent).and_then(|entry| entry.model.clone()).filter(|model| !model.trim().is_empty()).into_iter().collect();
        // Tests never read your Codex folder.
        if let Some(home) = std::env::var_os("HOME").filter(|_| !cfg!(test)) {
            known.extend(loomfox_core::agents::codex_models(std::path::Path::new(&home)));
        }
        known
    }

    /// What `fox`'s DM runs its next turn on.
    pub(in crate::shell) fn dm_choice_of(&self, company: &std::path::Path, fox: &FoxView) -> DmChoice {
        let mut pick = self.pick_of(&fox.id);
        // A pick of another agent that can no longer answer DMs (one an older build offered)
        // falls back to the bot's own.
        if pick.other.as_ref().is_some_and(|other| self.agents.spec(&other.agent).is_some_and(|spec| !spec.caps.one_shot.answers())) {
            pick.other = None;
        }
        let own = self.agents.worker_agent(&fox.agent);
        let mut choice = dm_choice(&own, &worker::model(company, &fox.id), &pick);
        // A bot on Ollama answers on its tag, on any agent that can run there.
        if let Some(tag) = self.agents.spec(&choice.agent).and_then(|spec| ollama_tag(company, &fox.id, spec.caps)) {
            choice.model = tag;
        }
        choice
    }

    /// The writer for `fox`'s DM's next turn: the agent chosen there with its model and effort,
    /// the bot's own soul and instructions, and which agent and model the answer is from.
    pub(in crate::shell) fn dm_writer(&self, company: &std::path::Path, fox: &FoxView) -> Result<(crate::shell::pages::hire_page::Writer, WrittenBy), String> {
        let choice = self.dm_choice_of(company, fox);
        if let Some(spec) = self.agents.spec(&choice.agent).filter(|spec| self.agents.detected && self.agents.location(spec).is_none()) {
            return Err(t!("dm.not_installed_here", name = spec.name).into_owned());
        }
        let mut writer = self.writer_on(company, fox, &choice.agent)?;
        // A bot on Ollama answers on its tag, whatever a pill was left on.
        let model = writer.ollama.as_ref().map_or(choice.model, |run| run.model.clone());
        writer.model = model.clone();
        writer.effort = choice.effort;
        Ok((writer, WrittenBy { agent: choice.agent, model }))
    }

    /// "Codex · Default" for an answer's header: the agent and model that wrote it. None for an
    /// answer from before Loomfox kept them.
    pub(in crate::shell) fn written_by_words(&self, agent: Option<&str>, model: Option<&str>) -> Option<String> {
        let agent = agent.filter(|agent| !agent.is_empty())?;
        let model = model.unwrap_or_default();
        let words = match self.agents.spec(agent) {
            Some(spec) => format!("{} · {}", spec.name, model_words(spec.caps, model)),
            None => format!("{agent} · {}", if model.is_empty() { t!("dm.default").into_owned() } else { model.to_string() }),
        };
        Some(words)
    }

    /// What a held file's chip says in `fox`'s DM when the agent chosen there can't open it
    /// ("Grok can't answer here"; see [`loomfox_core::hire::cant_read`]).
    pub(in crate::shell) fn dm_file_note(&self, fox: &FoxView) -> Option<crate::shell::organisms::prompt_input::Note> {
        let company = self.current_company()?;
        let choice = self.dm_choice_of(&company.path, fox);
        let spec = self.agents.spec(&choice.agent)?;
        let (caps, name) = (spec.caps, spec.name.clone());
        Some(std::rc::Rc::new(move |file: &std::path::Path| file_note(caps, &name, file)))
    }

    fn bot_choose(&mut self, fox: &str, edit: impl FnOnce(&mut Pick), cx: &mut Context<Self>) {
        self.direct.menu = None;
        self.update_company_ui(|ui| remember(&mut ui.dm_picks, fox, edit), cx);
    }

    /// "Use for Mira from now on" in `fox`'s DM: the agent and model chosen there become its own.
    fn bot_use_from_now_on(&mut self, fox: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let own = company.profile(fox).map(|view| self.agents.worker_agent(&view.agent)).unwrap_or_default();
        let mut pick = self.pick_of(fox);
        match use_from_now_on(&path, fox, &own, &mut pick) {
            Ok(()) => {
                let fox = fox.to_string();
                self.update_company_ui(|ui| remember(&mut ui.dm_picks, &fox, |kept| *kept = pick), cx);
                // Its bot page and every view of it read the new agent.
                self.co.bot.data.replace(None);
                self.reload(cx);
            },
            Err(error) => self.direct.error = Some(error),
        }
        self.direct.menu = None;
        cx.notify();
    }

    /// The DM's three pills, after shadcn's model selector with AI Elements' logos: the agent
    /// (its mark and name; every agent listed, those that can't answer greyed with why), the
    /// model (the chosen agent's models only, each with its maker's mark), and the effort (the
    /// chosen agent's levels; hidden when it has none).
    fn dm_pickers(&self, fox: &FoxView, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use crate::shell::atoms::logos::{agent_mark, model_mark};
        const SURFACE: &str = "dm";
        let Some(company) = self.current_company() else { return Vec::new() };
        let own = self.agents.worker_agent(&fox.agent);
        let saved = worker::model(&company.path, &fox.id);
        let choice = self.dm_choice_of(&company.path, fox);
        let detected = self.agents.detected;
        let rows = agent_rows(&self.agents.specs, |spec| detected.then(|| self.agents.location(spec).is_some()), &own);
        // A bot on Ollama: an agent that can't run there says it answers on its own cloud.
        let on_ollama = loomfox_core::ollama::runs_on(&company.path, &fox.id) == Ok(loomfox_core::ollama::RunsOn::Ollama);
        let named = |row: &AgentRow| match on_ollama && row.caps.ollama == loomfox_core::agents::Ollama::None {
            true => t!("dm.own_cloud", name = row.name).into_owned(),
            false => row.name.clone(),
        };
        let Some(chosen) = rows.iter().find(|row| row.id == choice.agent).or_else(|| rows.iter().find(|row| row.id == own)).cloned() else { return Vec::new() };
        let open = |which: Menu| self.direct.menu == Some((SURFACE, which));
        let muted = theme.muted_foreground;
        let mut pills = Vec::new();

        // Agent.
        let lead = agent_mark(&chosen.id, &chosen.name, 18.0).into_any_element();
        let mut menu = self.pill_menu(SURFACE, Some(lead), (None, named(&chosen)), Menu::Agent, theme, cx).width(px(320.0));
        for row in &rows {
            let mark = agent_mark(&row.id, &row.name, 16.0);
            if let Some(why) = row.why {
                // The reason in the row's own words, plain and greyed ("Codex · Not installed").
                menu = menu.item(MenuItem::new(format!("{} · {}", row.name, why_word(why))).icon(mark).disabled(true));
                continue;
            }
            let (id, agent, own) = (fox.id.clone(), row.id.clone(), own.clone());
            menu = menu.item(MenuItem::new(named(row)).icon(mark).radio(row.id == chosen.id).on_select(cx.listener(move |this, _, _, cx| {
                let (agent, own) = (agent.clone(), own.clone());
                this.bot_choose(&id, move |pick| choose_agent_in_dm(pick, &own, &agent), cx);
            })));
        }
        if choice.agent != own {
            let id = fox.id.clone();
            menu = menu.separator().item(MenuItem::new(t!("dm.use_from_now", name = fox.name).into_owned()).on_select(cx.listener(
                move |this, _, _, cx| this.bot_use_from_now_on(&id, cx),
            )));
        }
        pills.push(probed(format!("{SURFACE}-agent"), menu.into_any_element()));

        // Model: the chosen agent's.
        let row_saved = if chosen.id == own { saved.as_str() } else { "" };
        let known = if open(Menu::Model) { self.known_models(&chosen.id) } else { Vec::new() };
        let tag = ollama_tag(&company.path, &fox.id, chosen.caps);
        let models = match &tag {
            Some(tag) => vec![(tag.clone(), tag.clone())],
            None => with_known(dm_models(chosen.caps, row_saved), &known),
        };
        let lead = model_mark(&chosen.id, &chosen.name, &choice.model, 14.0, theme.foreground);
        let shown = model_words(chosen.caps, &choice.model);
        let mut menu = self.pill_menu(SURFACE, Some(lead), (None, shown), Menu::Model, theme, cx).width(px(240.0)).label(named(&chosen));
        for (value, label) in models {
            let selected = value == choice.model;
            let mark = model_mark(&chosen.id, &chosen.name, &value, 14.0, muted);
            let (id, agent, own) = (fox.id.clone(), chosen.id.clone(), own.clone());
            menu = menu.item(MenuItem::new(label).icon(mark).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                let (value, agent, own) = (value.clone(), agent.clone(), own.clone());
                this.bot_choose(&id, move |pick| choose_in_dm(pick, &own, &agent, value), cx);
            })));
        }
        if choice.agent == own && choice.model != saved {
            let id = fox.id.clone();
            menu = menu.separator().item(MenuItem::new(t!("dm.make_default", name = fox.name).into_owned()).on_select(cx.listener(
                move |this, _, _, cx| this.bot_use_from_now_on(&id, cx),
            )));
        }
        pills.push(probed(format!("{SURFACE}-model"), menu.into_any_element()));

        // Effort.
        let efforts = effort_choices(chosen.caps);
        if !efforts.is_empty() {
            let current = choice.effort.clone();
            let shown = if current.is_empty() { t!("dm.default").to_string() } else { label_of(&efforts, &current) };
            let mut menu = self.pill_menu(SURFACE, None, (Some(t!("dm.effort").to_string()), shown), Menu::Effort, theme, cx).label(t!("dm.effort").to_string());
            for (value, label) in efforts {
                let selected = value == current;
                let (id, own) = (fox.id.clone(), own.clone());
                menu = menu.item(MenuItem::new(label).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                    let (value, own) = (value.clone(), own.clone());
                    this.bot_choose(&id, move |pick| choose_effort_in_dm(pick, &own, value), cx);
                })));
            }
            pills.push(probed(format!("{SURFACE}-effort"), menu.into_any_element()));
        }
        pills
    }

    /// Writes the model `fox`'s boxes are using as its own, and drops the choice (it is the bot's now).
    fn bot_make_default(&mut self, fox: &str, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let mut pick = self.pick_of(fox);
        match make_default(&path, fox, &mut pick) {
            Ok(()) => {
                let fox = fox.to_string();
                self.update_company_ui(|ui| remember(&mut ui.dm_picks, &fox, |kept| kept.model = pick.model), cx);
            },
            Err(error) => self.direct.error = Some(error),
        }
        self.direct.menu = None;
        cx.notify();
    }

    /// The "8% context" pill of `fox`'s newest session (on task `task`, as (key, label), when the
    /// box is a task's), from what that session reported. None when it has no session or has
    /// reported no usage yet.
    pub(in crate::shell) fn context_of(&self, company: &crate::data::CompanyView, fox: &FoxView, surface: &str, task: Option<(&str, &str)>, theme: &Theme) -> Option<AnyElement> {
        let run = company
            .home
            .runs
            .iter()
            .filter(|run| run.fox.as_deref() == Some(fox.id.as_str()) && task.is_none_or(|(key, label)| matches!(run.task_key.as_deref(), Some(on) if on == key || on == label)))
            .max_by_key(|run| run.started)?;
        let context = crate::shell::organisms::run_trace::trace_of_session(&run.session, false).context?;
        let agent = self.agents.spec(&self.agents.worker_agent(&fox.agent)).map(|spec| spec.name.clone()).unwrap_or_else(|| "agent".into());
        let line = match task {
            Some((_, label)) => t!("dm.session_for", name = fox.name, agent = agent, label = label).into_owned(),
            None => t!("dm.latest_session", name = fox.name, agent = agent).into_owned(),
        };
        crate::shell::molecules::composer::context_pill(surface, &context, line, theme)
    }

    /// The pills for `fox`'s composer in box `surface` (`dm`, `tp`, `rp`): the model (hidden when
    /// its agent can't be given one) and the effort (hidden when its agent has no such setting).
    /// A DM's box picks the agent too ([`Self::dm_pickers`]); a task's chat and a reply run on
    /// their session's agent, so theirs pick only its model and effort.
    pub(in crate::shell) fn bot_pickers(&self, fox: &FoxView, surface: &'static str, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if surface == "dm" {
            return self.dm_pickers(fox, theme, cx);
        }
        let Some(company) = self.current_company() else { return Vec::new() };
        let agent = self.agents.worker_agent(&fox.agent);
        let Some(spec) = self.agents.spec(&agent) else { return Vec::new() };
        let saved = worker::model(&company.path, &fox.id);
        let pick = self.pick_of(&fox.id);
        let open = |which: Menu| self.direct.menu == Some((surface, which));
        let mut pills = Vec::new();

        let known = if open(Menu::Model) { self.known_models(&agent) } else { Vec::new() };
        let tag = ollama_tag(&company.path, &fox.id, spec.caps);
        let models = match &tag {
            Some(tag) => vec![(tag.clone(), tag.clone())],
            None => with_known(model_choices(spec.caps, &saved), &known),
        };
        if !models.is_empty() {
            let current = tag.clone().unwrap_or_else(|| effective_model(&saved, &pick));
            let shown = if current.is_empty() { t!("dm.default").into_owned() } else { label_of(&models, &current) };
            let lead = crate::shell::atoms::logos::model_mark(&agent, &spec.name, &current, 14.0, theme.foreground);
            let mut menu = self.pill_menu(surface, Some(lead), (None, shown), Menu::Model, theme, cx).label(spec.name.clone());
            for (value, label) in models {
                let selected = value == current;
                let id = fox.id.clone();
                let mark = crate::shell::atoms::logos::model_mark(&agent, &spec.name, &value, 14.0, theme.muted_foreground);
                menu = menu.item(MenuItem::new(label).icon(mark).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                    let value = value.clone();
                    this.bot_choose(&id, move |pick| pick.model = Some(value), cx);
                })));
            }
            if current != saved {
                let id = fox.id.clone();
                menu = menu.separator().item(MenuItem::new(t!("dm.make_default", name = fox.name).into_owned()).on_select(cx.listener(
                    move |this, _, _, cx| this.bot_make_default(&id, cx),
                )));
            }
            pills.push(probed(format!("{surface}-model"), menu.into_any_element()));
        }

        let efforts = effort_choices(spec.caps);
        if !efforts.is_empty() {
            let current = pick.effort.clone().unwrap_or_default();
            let shown = if current.is_empty() { t!("dm.default").to_string() } else { label_of(&efforts, &current) };
            let mut menu = self.pill_menu(surface, None, (Some(t!("dm.effort").to_string()), shown), Menu::Effort, theme, cx).label(t!("dm.effort").to_string());
            for (value, label) in efforts {
                let selected = value == current;
                let id = fox.id.clone();
                menu = menu.item(MenuItem::new(label).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                    let value = value.clone();
                    this.bot_choose(&id, move |pick| pick.effort = Some(value), cx);
                })));
            }
            pills.push(probed(format!("{surface}-effort"), menu.into_any_element()));
        }
        pills
    }

    /// The model and effort pills in a session's composer: that session's agent (a Codex session
    /// offers only Codex's models), its model defaulting to the one the session ran with (`ran`,
    /// `""` when unknown). The choice is the session's alone; nothing here changes the bot.
    pub(in crate::shell) fn session_pickers(&self, agent: &str, slot: &str, ran: &str, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(spec) = self.agents.spec(agent) else { return Vec::new() };
        let pick = self.tp.session_picks.get(slot).cloned().unwrap_or_default();
        let surface = "tp";
        let open = |which: Menu| self.direct.menu == Some((surface, which));
        let mut pills = Vec::new();
        let known = if open(Menu::Model) { self.known_models(agent) } else { Vec::new() };
        let models = with_known(model_choices(spec.caps, ran), &known);
        if !models.is_empty() {
            let current = effective_model(ran, &pick);
            let shown = if current.is_empty() { t!("dm.default").into_owned() } else { label_of(&models, &current) };
            let lead = crate::shell::atoms::logos::model_mark(agent, &spec.name, &current, 14.0, theme.foreground);
            let lead = probed(format!("tp-model-mark-{agent}"), lead);
            let mut menu = self.pill_menu(surface, Some(lead), (None, shown), Menu::Model, theme, cx).label(spec.name.clone());
            for (value, label) in models {
                let selected = value == current;
                let slot = slot.to_string();
                let mark = crate::shell::atoms::logos::model_mark(agent, &spec.name, &value, 14.0, theme.muted_foreground);
                menu = menu.item(MenuItem::new(label).icon(mark).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                    let value = value.clone();
                    this.session_choose(&slot, move |pick| pick.model = Some(value), cx);
                })));
            }
            pills.push(probed("tp-model", menu.into_any_element()));
        }
        let efforts = effort_choices(spec.caps);
        if !efforts.is_empty() {
            let current = pick.effort.clone().unwrap_or_default();
            let shown = if current.is_empty() { t!("dm.default").to_string() } else { label_of(&efforts, &current) };
            let mut menu = self.pill_menu(surface, None, (Some(t!("dm.effort").to_string()), shown), Menu::Effort, theme, cx).label(t!("dm.effort").to_string());
            for (value, label) in efforts {
                let selected = value == current;
                let slot = slot.to_string();
                menu = menu.item(MenuItem::new(label).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                    let value = value.clone();
                    this.session_choose(&slot, move |pick| pick.effort = Some(value), cx);
                })));
            }
            pills.push(probed("tp-effort", menu.into_any_element()));
        }
        pills
    }

    fn session_choose(&mut self, slot: &str, edit: impl FnOnce(&mut Pick), cx: &mut Context<Self>) {
        self.direct.menu = None;
        edit(self.tp.session_picks.entry(slot.to_string()).or_default());
        cx.notify();
    }

    /// A pill and its menu, opening above it, left-aligned.
    fn pill_menu(&self, surface: &'static str, lead: Option<AnyElement>, (name, value): (Option<String>, String), which: Menu, theme: &Theme, cx: &mut Context<Self>) -> DropdownMenu {
        let what = match which {
            Menu::Agent => "agent",
            Menu::Model => "model",
            Menu::Effort => "effort",
        };
        let open = self.direct.menu == Some((surface, which));
        let pill = crate::shell::molecules::composer::picker_pill(format!("{surface}-{what}-pill"), lead, name, value, theme);
        DropdownMenu::new(SharedString::from(format!("{surface}-{what}-menu")), open)
            .side(Side::Top)
            .width(px(192.0))
            .trigger(pill)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.direct.menu = open.then_some((surface, which));
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use loomfox_core::agents::{CLAUDE, CODEX, GEMINI, NONE, QWEN};

    use super::*;

    /// The Agent pill: another agent starts on its defaults; the bot's own drops the choice;
    /// picking the agent already chosen keeps its model.
    #[test]
    fn the_agent_pill_picks_an_agent_on_its_defaults() {
        let mut pick = Pick::default();
        choose_agent_in_dm(&mut pick, "claude", "codex");
        assert_eq!(pick.other.as_ref().map(|other| other.agent.as_str()), Some("codex"));
        choose_in_dm(&mut pick, "claude", "codex", "gpt-5-mini".into());
        choose_agent_in_dm(&mut pick, "claude", "codex");
        assert_eq!(pick.other.as_ref().map(|other| other.model.as_str()), Some("gpt-5-mini"));
        choose_agent_in_dm(&mut pick, "claude", "gemini");
        assert_eq!(pick.other.as_ref().map(|other| (other.agent.as_str(), other.model.as_str())), Some(("gemini", "")));
        choose_agent_in_dm(&mut pick, "claude", "claude");
        assert!(pick.other.is_none());
    }

    /// A chip names the agent that can't open its file.
    #[test]
    fn a_chip_says_which_agent_cant_open_it() {
        let png = std::path::Path::new("/f/shot.png");
        assert_eq!(file_note(&loomfox_core::agents::GROK, "Grok", png).as_deref(), Some("Grok can't answer here"));
        assert_eq!(file_note(&loomfox_core::agents::GEMINI, "Gemini CLI", png), None);
        assert_eq!(file_note(&CODEX, "Codex", png), None);
        assert_eq!(file_note(&CLAUDE, "Claude Code", std::path::Path::new("/f/a.txt")), None);
    }

    fn values(choices: &[(String, String)]) -> Vec<&str> {
        choices.iter().map(|(value, _)| value.as_str()).collect()
    }

    /// The model list is the agent's own, from its caps.
    #[test]
    fn the_models_come_from_the_agents_caps() {
        assert_eq!(values(&model_choices(&CLAUDE, "")), ["", "opus", "sonnet", "haiku"]);
        // An agent that takes a model but lists none offers its default, and the bot's own.
        assert_eq!(values(&model_choices(&CODEX, "")), [""]);
        assert_eq!(values(&model_choices(&CODEX, "gpt-x")), ["", "gpt-x"]);
        assert_eq!(values(&model_choices(&GEMINI, "")), [""]);
    }

    /// No model flag, no model pill; no effort setting, no effort pill.
    #[test]
    fn the_pills_hide_when_the_agent_cant_take_the_setting() {
        assert!(model_choices(&NONE, "").is_empty());
        assert!(model_choices(&QWEN, "opus").is_empty());
        assert!(effort_choices(&GEMINI).is_empty());
        assert!(effort_choices(&CODEX).is_empty());
        assert_eq!(values(&effort_choices(&CLAUDE)), ["", "low", "medium", "high", "xhigh", "max"]);
    }

    /// The choice becomes `--model X` (and `--effort`) on the next launch; unchosen is the bot's own.
    #[test]
    fn the_choice_becomes_flags_on_the_next_launch() {
        let pick = Pick { model: Some("haiku".into()), effort: Some("high".into()), other: None };
        let model = effective_model("opus", &pick);
        let mut args = loomfox_core::hire::one_shot_args(&CLAUDE, &model).unwrap();
        args.extend(loomfox_core::hire::effort_args(&CLAUDE, pick.effort.as_deref().unwrap_or_default()));
        assert!(args.iter().any(|arg| arg == "--model=haiku"));
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert_eq!(effective_model("opus", &Pick::default()), "opus");
        // "Default" is a choice too: the agent's own, not the bot's.
        assert_eq!(effective_model("opus", &Pick { model: Some(String::new()), effort: None, other: None }), "");
    }

    /// A run woken by a message starts with the chosen model and effort, last on the line.
    #[test]
    fn a_woken_run_starts_with_the_chosen_model_and_effort() {
        let mut spec = loomfox_agents::catalog::agents(&Default::default()).into_iter().find(|spec| spec.id == "claude").unwrap();
        apply_pick(&mut spec, &Pick { model: Some("haiku".into()), effort: Some("high".into()), other: None });
        assert!(spec.args.windows(2).any(|w| w == ["--model", "haiku"]));
        assert!(spec.args.windows(2).any(|w| w == ["--effort", "high"]));
        let mut plain = loomfox_agents::catalog::agents(&Default::default()).into_iter().find(|spec| spec.id == "claude").unwrap();
        let before = plain.args.clone();
        apply_pick(&mut plain, &Pick::default());
        assert_eq!(plain.args, before);
    }

    /// A choice is kept for its own bot's DM, not another's.
    #[test]
    fn the_choice_is_remembered_per_dm() {
        let mut picks = std::collections::BTreeMap::new();
        remember(&mut picks, "wren", |pick| pick.model = Some("haiku".into()));
        remember(&mut picks, "wren", |pick| pick.effort = Some("low".into()));
        assert_eq!(picks["wren"], Pick { model: Some("haiku".into()), effort: Some("low".into()), other: None });
        assert!(!picks.contains_key("fern"));
    }

    /// A choice leaves the bot's saved model alone; only "Make default" writes it.
    #[test]
    fn make_default_writes_the_bot_and_a_choice_alone_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let co = tmp.path();
        std::fs::create_dir_all(co.join("foxes/wren")).unwrap();
        std::fs::write(co.join("foxes/wren/fox.toml"), "name = \"Wren\"\nmodel = \"opus\"\n").unwrap();
        let mut pick = Pick { model: Some("haiku".into()), effort: Some("high".into()), other: None };
        assert_eq!(worker::model(co, "wren"), "opus");
        make_default(co, "wren", &mut pick).unwrap();
        assert_eq!(worker::model(co, "wren"), "haiku");
        assert_eq!(pick, Pick { model: None, effort: Some("high".into()), other: None });
    }

    /// The choice survives a restart: it is saved with the company's view state.
    #[test]
    fn the_choice_is_saved_with_the_company_state() {
        let mut ui = crate::ui_state::CompanyUi::default();
        remember(&mut ui.dm_picks, "wren", |pick| pick.model = Some("sonnet".into()));
        let again: crate::ui_state::CompanyUi = serde_json::from_str(&serde_json::to_string(&ui).unwrap()).unwrap();
        assert_eq!(again.dm_picks["wren"].model.as_deref(), Some("sonnet"));
    }

    fn spec(id: &str) -> loomfox_agents::catalog::AgentSpec {
        loomfox_agents::catalog::agents(&Default::default()).into_iter().find(|spec| spec.id == id).unwrap()
    }

    fn ids(rows: &[AgentRow]) -> Vec<(&str, Option<&str>)> {
        rows.iter().map(|row| (row.id.as_str(), row.why)).collect()
    }

    /// The DM lists the agents that answer one-shot calls; one not installed is greyed with why,
    /// an installed one that can't answer is greyed too, and modes of another agent fold away.
    #[test]
    fn the_dm_lists_agents_that_can_answer_and_greys_the_rest() {
        let specs = loomfox_agents::catalog::agents(&Default::default());
        let here = |ids: &'static [&'static str]| move |spec: &loomfox_agents::catalog::AgentSpec| Some(ids.contains(&spec.id.as_str()));
        const MISSING: Option<&str> = Some(NOT_INSTALLED);
        let both = agent_rows(&specs, here(&["claude", "claude-teams", "codex"]), "claude");
        assert_eq!(
            ids(&both),
            [("claude", None), ("codex", None), ("gemini", MISSING)]
        );
        let all = agent_rows(&specs, here(&["claude", "codex", "gemini", "cursor-agent", "grok", "devin"]), "claude");
        assert_eq!(
            ids(&all),
            [("claude", None), ("codex", None), ("gemini", None), ("cursor-agent", Some(NOT_SAFE)), ("grok", Some(NOT_SAFE)), ("devin", Some(NOT_SAFE))],
            "Cursor, Grok and Devin can't be held to a DM's limits"
        );
        // The bot's own agent always shows, even a mode of another or one that can't answer.
        let teams = agent_rows(&specs, here(&["claude", "claude-teams", "codex"]), "claude-teams");
        assert!(ids(&teams).contains(&("claude-teams", None)));
        // Before detection finishes nothing is greyed as missing.
        assert!(ids(&agent_rows(&specs, |_| None, "claude")).iter().all(|(_, why)| why.is_none()));
        // An agent switched off in Settings › Agents isn't offered.
        let mut off = specs.clone();
        off.iter_mut().find(|spec| spec.id == "codex").unwrap().enabled = false;
        assert!(!ids(&agent_rows(&off, here(&["claude", "codex"]), "claude")).iter().any(|(id, _)| *id == "codex"));
    }

    /// A pick of another agent is the DM's alone: its model and effort, and the bot's own agent's
    /// shared model untouched. Back on the bot's own agent, the shared choice is used again.
    #[test]
    fn another_agent_is_the_dms_choice_alone() {
        let mut pick = Pick { model: Some("haiku".into()), effort: Some("high".into()), other: None };
        assert_eq!(dm_choice("claude", "opus", &pick), DmChoice { agent: "claude".into(), model: "haiku".into(), effort: "high".into() });
        choose_in_dm(&mut pick, "claude", "codex", String::new());
        assert_eq!(dm_choice("claude", "opus", &pick), DmChoice { agent: "codex".into(), model: String::new(), effort: String::new() });
        // A task's chat and a reply still read the shared model and effort only.
        assert_eq!(effective_model("opus", &pick), "haiku");
        let mut woken = spec("claude");
        apply_pick(&mut woken, &pick);
        assert!(woken.args.windows(2).any(|w| w == ["--model", "haiku"]));
        choose_effort_in_dm(&mut pick, "claude", "low".into());
        assert_eq!(pick.other.as_ref().unwrap().effort, "low");
        assert_eq!(pick.effort.as_deref(), Some("high"));
        choose_in_dm(&mut pick, "claude", "claude", "sonnet".into());
        assert_eq!(pick.other, None);
        assert_eq!(dm_choice("claude", "opus", &pick), DmChoice { agent: "claude".into(), model: "sonnet".into(), effort: "high".into() });
    }

    /// The pick survives a restart with the company's view state, the other agent included.
    #[test]
    fn the_agent_pick_is_saved_with_the_company_state() {
        let mut ui = crate::ui_state::CompanyUi::default();
        remember(&mut ui.dm_picks, "mira", |pick| choose_in_dm(pick, "claude", "codex", String::new()));
        let again: crate::ui_state::CompanyUi = serde_json::from_str(&serde_json::to_string(&ui).unwrap()).unwrap();
        assert_eq!(dm_choice("claude", "", &again.dm_picks["mira"]).agent, "codex");
        // A pick saved before agents could be picked still reads.
        let old: crate::ui_state::CompanyUi = serde_json::from_str(r#"{"dm_picks":{"mira":{"model":"haiku","effort":null}}}"#).unwrap();
        assert_eq!(old.dm_picks["mira"].other, None);
    }

    /// Picking Codex leaves the bot hired on Claude Code; only "Use for Mira from now on" changes
    /// its agent (and model), and drops the DM's choice.
    #[test]
    fn only_use_from_now_on_changes_the_bots_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let co = tmp.path();
        std::fs::create_dir_all(co.join("foxes/mira")).unwrap();
        std::fs::write(co.join("foxes/mira/fox.toml"), "name = \"Mira\"\nagent = \"claude\"\nmodel = \"opus\"\n").unwrap();
        let mut pick = Pick::default();
        choose_in_dm(&mut pick, "claude", "codex", String::new());
        assert_eq!((worker::agent(co, "mira"), worker::model(co, "mira")), ("claude".to_string(), "opus".to_string()));
        use_from_now_on(co, "mira", "claude", &mut pick).unwrap();
        assert_eq!((worker::agent(co, "mira"), worker::model(co, "mira")), ("codex".to_string(), String::new()));
        assert_eq!(pick, Pick::default());
        // On its own agent it is Make default: the model only.
        let mut pick = Pick { model: Some("gpt-x".into()), ..Pick::default() };
        use_from_now_on(co, "mira", "codex", &mut pick).unwrap();
        assert_eq!((worker::agent(co, "mira"), worker::model(co, "mira")), ("codex".to_string(), "gpt-x".to_string()));
    }

    /// The effort pill follows the chosen agent: Claude Code's levels, none for Codex.
    #[test]
    fn the_effort_pill_follows_the_chosen_agent() {
        let specs = loomfox_agents::catalog::agents(&Default::default());
        let rows = agent_rows(&specs, |_| Some(true), "claude");
        let caps_of = |id: &str| rows.iter().find(|row| row.id == id).unwrap().caps;
        assert_eq!(values(&effort_choices(caps_of("claude"))), ["", "low", "medium", "high", "xhigh", "max"]);
        assert!(effort_choices(caps_of("codex")).is_empty());
        assert_eq!(values(&dm_models(caps_of("codex"), "")), [""]);
        assert_eq!(model_words(caps_of("codex"), ""), "Default");
        assert_eq!(model_words(caps_of("claude"), "haiku"), label_of(&model_choices(&CLAUDE, ""), "haiku"));
    }

    /// The next DM answer runs on the chosen agent's one-shot call, read-only, the attachments'
    /// private folder granted to each: Claude Code its Read tool there, Codex its read-only sandbox.
    #[test]
    fn each_agent_gets_its_own_one_shot_call() {
        let dir = tempfile::tempdir().unwrap();
        let files = loomfox_core::platform::real_path(dir.path()).unwrap();
        let claude = loomfox_core::hire::one_shot_args_reading(&CLAUDE, "haiku", Some(&files)).unwrap();
        assert!(claude.iter().any(|arg| arg == "--model=haiku"));
        assert!(claude.contains(&format!("--add-dir={}", files.display())));
        let codex = loomfox_core::hire::one_shot_args_reading(&CODEX, "", Some(&files)).unwrap();
        assert_eq!(codex[..5], ["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "--sandbox=read-only"]);
        assert!(!codex.iter().any(|arg| arg.starts_with("--model")));
        let gemini = loomfox_core::hire::one_shot_args_reading(&GEMINI, "", Some(&files)).unwrap();
        assert!(gemini.contains(&format!("--include-directories={}", files.display())) && gemini.iter().any(|arg| arg == "--approval-mode=plan"));
        assert!(loomfox_core::hire::effort_args(&CODEX, "high").is_empty());
    }

    /// With stub agents (no real Claude Code or Codex): the call the DM makes reaches the chosen
    /// agent's program with its own flags, and the prompt on stdin.
    #[cfg(unix)]
    #[test]
    fn a_dm_answer_runs_the_chosen_agents_program() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for name in ["claude", "codex", "gemini"] {
            let stub = dir.path().join(name);
            std::fs::write(&stub, format!("#!/bin/sh\necho {name} \"$@\"\ncat\n")).unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let scratch = dir.path().join("scratch");
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let timeout = std::time::Duration::from_secs(10);
        for (caps, name, model) in [(&CLAUDE, "claude", "haiku"), (&CODEX, "codex", ""), (&GEMINI, "gemini", "")] {
            let call = loomfox_core::hire::one_shot_call(caps, model, "", "Be Mira.", "How is it going?", None, &scratch).unwrap();
            let out = loomfox_core::hire::run_call(&dir.path().join(name), &call, &path, timeout).unwrap();
            let (argv, stdin) = out.split_once('\n').unwrap();
            assert!(argv.starts_with(&format!("{name} ")), "{out}");
            assert!(stdin.contains("How is it going?") && !argv.contains("How is it going?") && !argv.contains("Be Mira."), "{out}");
            match name {
                "codex" => assert!(argv.contains("--sandbox=read-only") && stdin.contains("<instructions>"), "{out}"),
                "gemini" => assert!(argv.contains("--approval-mode=plan") && stdin.contains("<instructions>"), "{out}"),
                _ => assert!(argv.contains("--model=haiku") && argv.contains("--append-system-prompt-file="), "{out}"),
            }
        }
    }

    /// Codex lists the models its setup names after its default; an agent that can't be given a
    /// model gets none, and a model already listed isn't repeated.
    #[test]
    fn codex_offers_the_models_its_setup_names() {
        let known = ["gpt-5-codex".to_string(), "gpt-5-mini".to_string(), String::new()];
        assert_eq!(values(&with_known(dm_models(&CODEX, ""), &known)), ["", "gpt-5-codex", "gpt-5-mini"]);
        assert_eq!(values(&with_known(model_choices(&CODEX, "gpt-5-codex"), &known)), ["", "gpt-5-codex", "gpt-5-mini"]);
        assert!(with_known(model_choices(&QWEN, ""), &known).is_empty());
        assert_eq!(model_words(&CODEX, "gpt-5-mini"), "gpt-5-mini");
    }
}
