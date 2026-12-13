//! The model and effort pills in a DM's composer, after hyuskui's Model Selector: each is a 32px
//! outlined pill with its value and a chevron that opens a 192px menu of radio items. The models
//! and efforts are the bot's own agent's (`loomfox_core::agents::Caps`); a choice is that DM's
//! for its next turn and leaves the bot's saved model alone unless "Make default" is used.

use gpui::{AnyElement, Context, IntoElement, SharedString, px};
use loomfox_core::agents::Caps;
use loomfox_core::worker;

use crate::data::FoxView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Side;

pub(in crate::shell) use crate::ui_state::DmPick as Pick;

/// Which pill's menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Menu {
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
        vec![(String::new(), "Default".into())]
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
    std::iter::once((String::new(), "Default".to_string()))
        .chain(caps.efforts.iter().map(|level| (level.to_string(), capitalised(level))))
        .collect()
}

fn capitalised(word: &str) -> String {
    if word == "xhigh" {
        return "Extra high".into();
    }
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Puts `pick`'s model and effort on `spec`'s command line, after the bot's own (the agent takes
/// the last): a run woken by a message in a task's chat or a reply starts with what was chosen.
pub(in crate::shell) fn apply_pick(spec: &mut loomfox_agents::catalog::AgentSpec, pick: &Pick) {
    if let (Some(flag), Some(model)) = (spec.caps.model_flag, pick.model.as_deref().filter(|model| !model.is_empty())) {
        spec.args.extend([flag.to_string(), model.to_string()]);
    }
    spec.args.extend(loomfox_core::hire::effort_args(spec.caps, pick.effort.as_deref().unwrap_or_default()));
}

/// The model the next turn runs with: this DM's choice, else the bot's saved one.
pub(in crate::shell) fn effective_model(saved: &str, pick: &Pick) -> String {
    pick.model.clone().unwrap_or_else(|| saved.to_string())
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

    /// The writer for this DM's next turn, with its model and effort as chosen.
    pub(in crate::shell) fn dm_chosen(&self, mut writer: crate::shell::pages::hire_page::Writer) -> crate::shell::pages::hire_page::Writer {
        let pick = self.dm_pick();
        writer.model = effective_model(&writer.model, &pick);
        writer.effort = pick.effort.unwrap_or_default();
        writer
    }

    fn bot_choose(&mut self, fox: &str, edit: impl FnOnce(&mut Pick), cx: &mut Context<Self>) {
        self.direct.menu = None;
        self.update_company_ui(|ui| remember(&mut ui.dm_picks, fox, edit), cx);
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
            Some((_, label)) => format!("{}'s {agent} session for {label}.", fox.name),
            None => format!("{}'s latest {agent} session.", fox.name),
        };
        crate::shell::molecules::composer::context_pill(surface, &context, line, theme)
    }

    /// The pills for `fox`'s composer in box `surface` (`dm`, `tp`, `rp`): the model (hidden when
    /// its agent can't be given one) and the effort (hidden when its agent has no such setting).
    pub(in crate::shell) fn bot_pickers(&self, fox: &FoxView, surface: &'static str, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let agent = self.agents.worker_agent(&fox.agent);
        let Some(spec) = self.agents.spec(&agent) else { return Vec::new() };
        let saved = worker::model(&company.path, &fox.id);
        let pick = self.pick_of(&fox.id);
        let open = |which: Menu| self.direct.menu == Some((surface, which));
        let mut pills = Vec::new();

        let models = model_choices(spec.caps, &saved);
        if !models.is_empty() {
            let current = effective_model(&saved, &pick);
            let shown = if current.is_empty() { "Default".into() } else { label_of(&models, &current) };
            let mut menu = self.pill_menu(surface, (None, shown), open(Menu::Model), Menu::Model, theme, cx).label(spec.name.clone()).separator();
            for (value, label) in models {
                let selected = value == current;
                let id = fox.id.clone();
                menu = menu.item(MenuItem::new(label).radio(selected).on_select(cx.listener(move |this, _, _, cx| {
                    let value = value.clone();
                    this.bot_choose(&id, move |pick| pick.model = Some(value), cx);
                })));
            }
            if current != saved {
                let id = fox.id.clone();
                menu = menu.separator().item(MenuItem::new(format!("Make default for {}", fox.name)).on_select(cx.listener(
                    move |this, _, _, cx| this.bot_make_default(&id, cx),
                )));
            }
            pills.push(probed(format!("{surface}-model"), menu.into_any_element()));
        }

        let efforts = effort_choices(spec.caps);
        if !efforts.is_empty() {
            let current = pick.effort.clone().unwrap_or_default();
            let shown = if current.is_empty() { "Default".to_string() } else { label_of(&efforts, &current) };
            let mut menu = self.pill_menu(surface, (Some("Effort"), shown), open(Menu::Effort), Menu::Effort, theme, cx).label("Effort").separator();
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

    /// A pill and its menu, opening above it, left-aligned.
    fn pill_menu(&self, surface: &'static str, (name, value): (Option<&'static str>, String), open: bool, which: Menu, theme: &Theme, cx: &mut Context<Self>) -> DropdownMenu {
        let what = match which {
            Menu::Model => "model",
            Menu::Effort => "effort",
        };
        let pill = crate::shell::molecules::composer::picker_pill(format!("{surface}-{what}-pill"), name, value, theme);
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
        let pick = Pick { model: Some("haiku".into()), effort: Some("high".into()) };
        let model = effective_model("opus", &pick);
        let mut args = loomfox_core::hire::one_shot_args(&CLAUDE, &model, "").unwrap();
        args.extend(loomfox_core::hire::effort_args(&CLAUDE, pick.effort.as_deref().unwrap_or_default()));
        assert!(args.windows(2).any(|w| w == ["--model", "haiku"]));
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert_eq!(effective_model("opus", &Pick::default()), "opus");
        // "Default" is a choice too: the agent's own, not the bot's.
        assert_eq!(effective_model("opus", &Pick { model: Some(String::new()), effort: None }), "");
    }

    /// A run woken by a message starts with the chosen model and effort, last on the line.
    #[test]
    fn a_woken_run_starts_with_the_chosen_model_and_effort() {
        let mut spec = loomfox_agents::catalog::agents(&Default::default()).into_iter().find(|spec| spec.id == "claude").unwrap();
        apply_pick(&mut spec, &Pick { model: Some("haiku".into()), effort: Some("high".into()) });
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
        assert_eq!(picks["wren"], Pick { model: Some("haiku".into()), effort: Some("low".into()) });
        assert!(!picks.contains_key("fern"));
    }

    /// A choice leaves the bot's saved model alone; only "Make default" writes it.
    #[test]
    fn make_default_writes_the_bot_and_a_choice_alone_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let co = tmp.path();
        std::fs::create_dir_all(co.join("foxes/wren")).unwrap();
        std::fs::write(co.join("foxes/wren/fox.toml"), "name = \"Wren\"\nmodel = \"opus\"\n").unwrap();
        let mut pick = Pick { model: Some("haiku".into()), effort: Some("high".into()) };
        assert_eq!(worker::model(co, "wren"), "opus");
        make_default(co, "wren", &mut pick).unwrap();
        assert_eq!(worker::model(co, "wren"), "haiku");
        assert_eq!(pick, Pick { model: None, effort: Some("high".into()) });
    }

    /// The choice survives a restart: it is saved with the company's view state.
    #[test]
    fn the_choice_is_saved_with_the_company_state() {
        let mut ui = crate::ui_state::CompanyUi::default();
        remember(&mut ui.dm_picks, "wren", |pick| pick.model = Some("sonnet".into()));
        let again: crate::ui_state::CompanyUi = serde_json::from_str(&serde_json::to_string(&ui).unwrap()).unwrap();
        assert_eq!(again.dm_picks["wren"].model.as_deref(), Some("sonnet"));
    }
}
