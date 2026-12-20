//! A bot's settings as its page edits them: what is saved on disk, and the draft the tabs
//! change. Nothing here writes until Save ([`apply`]); Discard puts the draft back to the saved
//! values. One-shot actions (Pause, Remove, Add skill, a portrait, adding a site or a sign-in)
//! write at once and then [`BotDraft::rebase`] the draft onto what they wrote.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use loomfox_core::browser::{self, ACTIONS, Browser};
use loomfox_core::fox;
use loomfox_core::usage::OnLimit;
use loomfox_core::worker::{self, ASK_BEFORE};

/// Every setting the bot page edits, as plain values. Text is kept as typed; [`Values::same`]
/// compares it trimmed, and money by its amount.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct Values {
    pub name: String,
    pub role: String,
    /// A bot id, or `GOD` (you).
    pub reports_to: String,
    pub instructions: String,
    pub soul: String,
    pub agent: String,
    pub model: String,
    /// Its agent's own cloud, or Ollama (with [`Self::model`] an Ollama tag).
    pub runs_on: loomfox_core::ollama::RunsOn,
    pub max_tasks: u32,
    pub use_user_setup: bool,
    pub may_propose_foxes: bool,
    pub may_publish_without_asking: bool,
    /// The `ASK_BEFORE` keys it asks you before.
    pub ask_before: BTreeSet<String>,
    /// The connectors it has, by id.
    pub connectors: BTreeSet<String>,
    /// Connector id → access level other than `write` (`ask`, `read`).
    pub access: BTreeMap<String, &'static str>,
    /// Dollars, as typed; empty is no limit.
    pub monthly: String,
    pub per_task: String,
    /// The budget's alert and what happens when it runs out; None without a budget.
    pub alert: Option<u64>,
    pub on_limit: Option<OnLimit>,
    /// Its own skills (in its folder), by name.
    pub skills: BTreeSet<String>,
    pub browser: Browser,
}

impl Values {
    /// Bot `id`'s settings in `company`, as saved.
    pub(in crate::shell) fn read(company: &Path, id: &str) -> Result<Values, String> {
        let found = loomfox_core::Company { id: String::new(), name: String::new(), path: company.to_path_buf() }
            .foxes()
            .into_iter()
            .find(|fox| fox.id == id)
            .ok_or_else(|| format!("No bot {id} here."))?;
        let settings = worker::settings(company, id)?;
        let access = settings
            .access
            .iter()
            .map(|(connector, value)| (connector.clone(), worker::access_level(Some(value))))
            .filter(|(_, level)| *level != "write")
            .collect();
        Ok(Values {
            name: found.name.clone(),
            role: found.role.clone().unwrap_or_default(),
            reports_to: if found.reports_to.is_empty() { fox::GOD.to_string() } else { found.reports_to.clone() },
            instructions: settings.instructions.trim().to_string(),
            soul: settings.soul.trim().to_string(),
            agent: found.agent.clone(),
            model: worker::model(company, id),
            runs_on: loomfox_core::ollama::runs_on(company, id)?,
            max_tasks: settings.max_tasks.unwrap_or(1),
            use_user_setup: settings.use_user_setup,
            may_propose_foxes: found.may_propose_foxes,
            may_publish_without_asking: found.may_publish_without_asking,
            ask_before: settings.ask_before.iter().cloned().collect(),
            connectors: found.connectors.iter().cloned().collect(),
            access,
            monthly: found.budget.map(|budget| format!("{:.2}", budget.limit as f64 / 100.0)).unwrap_or_default(),
            per_task: settings.per_task_usd.map(|usd| format!("{usd:.2}")).unwrap_or_default(),
            alert: found.budget.map(|budget| budget.soft_pct),
            on_limit: found.budget.map(|budget| budget.on_limit),
            skills: loomfox_core::skills::level_skills(&found.path).into_iter().map(|skill| skill.name).collect(),
            browser: browser::browser(company, id)?,
        })
    }

    /// The access level the bot has to `connector`.
    pub(in crate::shell) fn access_of(&self, connector: &str) -> &'static str {
        self.access.get(connector).copied().unwrap_or("write")
    }

    /// The same settings, ignoring spaces around text and how an amount is written.
    pub(in crate::shell) fn same(&self, other: &Values) -> bool {
        self.normal() == other.normal()
    }

    fn normal(&self) -> Values {
        let mut out = self.clone();
        for text in [&mut out.name, &mut out.role, &mut out.instructions, &mut out.soul, &mut out.model] {
            *text = text.trim().to_string();
        }
        for money in [&mut out.monthly, &mut out.per_task] {
            *money = normal_money(money);
        }
        out
    }
}

/// "$12", "12" and "12.00" alike; anything that isn't an amount stays as typed.
fn normal_money(text: &str) -> String {
    let text = text.trim().trim_start_matches('$').trim();
    match text.parse::<f64>() {
        Ok(usd) => format!("{usd:.2}"),
        Err(_) => text.to_string(),
    }
}

/// What a bot's page holds between its Save and the last change made on any tab.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct BotDraft {
    pub saved: Values,
    /// The draft's choices. Text fields live in their inputs; [`super::bot_page`] reads them
    /// in before comparing or saving.
    pub edit: Values,
}

impl BotDraft {
    pub(in crate::shell) fn new(saved: Values) -> Self {
        BotDraft { edit: saved.clone(), saved }
    }

    /// Back to what is saved.
    pub(in crate::shell) fn discard(&mut self) {
        self.edit = self.saved.clone();
    }

    /// `fresh` is what is on disk now (after a one-shot action, a save that stopped partway, or
    /// a change made elsewhere): every setting the draft hasn't changed follows it, and every
    /// change the draft made is kept.
    pub(in crate::shell) fn rebase(&mut self, fresh: Values) {
        let (old, edit) = (&self.saved, &mut self.edit);
        macro_rules! follow {
            ($($field:ident),*) => {$(
                if edit.$field == old.$field {
                    edit.$field = fresh.$field.clone();
                }
            )*};
        }
        follow!(
            name, role, reports_to, instructions, soul, agent, model, runs_on, max_tasks, use_user_setup, may_propose_foxes,
            may_publish_without_asking, ask_before, connectors, access, monthly, per_task, alert, on_limit
        );
        // Skills and sites are added and removed at once; the draft keeps only its own
        // choices about the ones still there.
        let removed: BTreeSet<String> = old.skills.difference(&edit.skills).cloned().collect();
        edit.skills = fresh.skills.difference(&removed).cloned().collect();
        let mut rules = fresh.browser.clone();
        for site in &mut rules.sites {
            let was = old.browser.sites.iter().find(|old| old.host == site.host).map(|old| old.access);
            let now = edit.browser.sites.iter().find(|now| now.host == site.host).map(|now| now.access);
            if let (Some(was), Some(now)) = (was, now)
                && was != now
            {
                site.access = now;
            }
        }
        for (ix, action) in rules.actions.iter_mut().enumerate() {
            if edit.browser.actions.get(ix) != old.browser.actions.get(ix)
                && let Some(now) = edit.browser.actions.get(ix)
            {
                *action = *now;
            }
        }
        if edit.browser.other_sites != old.browser.other_sites {
            rules.other_sites = edit.browser.other_sites;
        }
        if edit.browser.ask_each_password != old.browser.ask_each_password {
            rules.ask_each_password = edit.browser.ask_each_password;
        }
        if edit.browser.pause_for_password != old.browser.pause_for_password {
            rules.pause_for_password = edit.browser.pause_for_password;
        }
        edit.browser = rules;
        self.saved = fresh;
    }
}

/// Writes every setting `edit` changes from `saved` for bot `id`, through the same setters the
/// rest of Loomfox uses. Checks the name and the amounts before anything is written. The
/// monthly limit and what happens when it runs out are left to the caller when `budget` is
/// false (a bot stopped by its budget resumes through its own path).
pub(in crate::shell) fn apply(company: &Path, id: &str, saved: &Values, edit: &Values, budget: bool) -> Result<(), String> {
    let (old, new) = (saved.normal(), edit.normal());
    let name = if new.name != old.name {
        let others: Vec<String> = loomfox_core::Company { id: String::new(), name: String::new(), path: company.to_path_buf() }
            .foxes()
            .into_iter()
            .filter(|fox| fox.id != id)
            .map(|fox| fox.name)
            .collect();
        Some(fox::validate_display_name(&new.name, &others)?)
    } else {
        None
    };
    let monthly = money(&new.monthly, &old.monthly, "A budget is a number of dollars above 0.")?;
    let per_task = money(&new.per_task, &old.per_task, "A limit is a number of dollars.")?;
    if let Some(name) = name {
        fox::set_name(company, id, &name)?;
    }
    if new.role != old.role {
        fox::set_role(company, id, &new.role)?;
    }
    if new.reports_to != old.reports_to {
        fox::set_reports_to(company, id, &new.reports_to)?;
    }
    if new.instructions != old.instructions {
        worker::set_instructions(company, id, &new.instructions)?;
    }
    if new.soul != old.soul {
        worker::set_soul(company, id, &new.soul)?;
    }
    // The agent first: a new agent clears the model, then the draft's model is written.
    if new.agent != old.agent {
        worker::set_agent(company, id, &new.agent)?;
        worker::set_model(company, id, "")?;
    }
    if new.model != old.model || (new.agent != old.agent && !new.model.is_empty()) {
        worker::set_model(company, id, &new.model)?;
    }
    // After the model, so a bot is never on Ollama with the cloud's model name.
    if new.runs_on != old.runs_on {
        worker::set_runs_on(company, id, new.runs_on)?;
    }
    if new.max_tasks != old.max_tasks {
        worker::set_max_tasks(company, id, new.max_tasks)?;
    }
    if new.use_user_setup != old.use_user_setup {
        worker::set_use_user_setup(company, id, new.use_user_setup)?;
    }
    if new.may_propose_foxes != old.may_propose_foxes {
        fox::set_permission(company, id, "may_propose_foxes", new.may_propose_foxes)?;
    }
    if new.may_publish_without_asking != old.may_publish_without_asking {
        fox::set_permission(company, id, "may_publish_without_asking", new.may_publish_without_asking)?;
    }
    for (key, _) in ASK_BEFORE {
        let on = new.ask_before.contains(*key);
        if on != old.ask_before.contains(*key) {
            worker::set_ask_before(company, id, key, on)?;
        }
    }
    for connector in old.connectors.symmetric_difference(&new.connectors) {
        worker::set_connector(company, id, connector, new.connectors.contains(connector))?;
    }
    let touched: BTreeSet<&String> = old.access.keys().chain(new.access.keys()).collect();
    for connector in touched {
        let level = new.access_of(connector);
        if level != old.access_of(connector) {
            worker::set_access_level(company, id, connector, level)?;
        }
    }
    if let Some(usd) = per_task {
        worker::set_per_task_usd(company, id, usd)?;
    }
    if new.alert != old.alert
        && let Some(pct) = new.alert
    {
        fox::set_budget_alert(company, id, pct)?;
    }
    if budget {
        if let Some(usd) = monthly {
            fox::set_monthly_budget(company, id, usd)?;
        }
        if new.on_limit != old.on_limit
            && let Some(on_limit) = new.on_limit
        {
            fox::set_on_limit(company, id, on_limit)?;
        }
    }
    let folder = fox::fox_dir(company, id)?;
    for skill in old.skills.difference(&new.skills) {
        loomfox_core::skills::remove_skill(&folder, skill)?;
    }
    let (was, now) = (&old.browser, &new.browser);
    for (ix, action) in ACTIONS.iter().enumerate() {
        if let Some(policy) = now.actions.get(ix).filter(|policy| was.actions.get(ix) != Some(*policy)) {
            browser::set_action(company, id, action.key, *policy)?;
        }
    }
    for site in &now.sites {
        if was.sites.iter().any(|old| old.host == site.host && old.access != site.access) {
            browser::set_site(company, id, &site.host, site.access)?;
        }
    }
    if now.other_sites != was.other_sites {
        browser::set_other_sites(company, id, now.other_sites)?;
    }
    if now.pause_for_password != was.pause_for_password {
        browser::set_pause_for_password(company, id, now.pause_for_password)?;
    }
    if now.ask_each_password != was.ask_each_password {
        browser::set_ask_each_password(company, id, now.ask_each_password)?;
    }
    Ok(())
}

/// A changed amount, checked: None when it didn't change.
fn money(new: &str, old: &str, refused: &str) -> Result<Option<f64>, String> {
    if new == old {
        return Ok(None);
    }
    new.parse::<f64>().map(Some).map_err(|_| refused.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomfox_core::browser::Policy;

    fn company() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("foxes/wren")).unwrap();
        std::fs::write(tmp.path().join("foxes/wren/fox.toml"), "name = \"Wren\"\nrole = \"design\"\n").unwrap();
        std::fs::create_dir_all(tmp.path().join("foxes/fern")).unwrap();
        std::fs::write(tmp.path().join("foxes/fern/fox.toml"), "name = \"Fern\"\n").unwrap();
        tmp
    }

    fn files(company: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for entry in walk(&company.join("foxes/wren")) {
            out.push((entry.display().to_string(), std::fs::read_to_string(&entry).unwrap_or_default()));
        }
        out.sort();
        out
    }

    fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() { out.extend(walk(&path)) } else { out.push(path) }
        }
        out
    }

    #[test]
    fn the_draft_is_dirty_until_save_and_files_change_only_on_save() {
        let tmp = company();
        let co = tmp.path();
        let mut draft = BotDraft::new(Values::read(co, "wren").unwrap());
        assert!(draft.edit.same(&draft.saved));
        let before = files(co);
        draft.edit.role = "Creative director".into();
        draft.edit.soul = "# Wren\n\nWarm palettes.".into();
        draft.edit.instructions = "Three rough directions first.".into();
        draft.edit.reports_to = "fern".into();
        draft.edit.max_tasks = 3;
        draft.edit.may_propose_foxes = false;
        draft.edit.ask_before.insert("merge".into());
        draft.edit.monthly = "$40".into();
        draft.edit.browser.actions[0] = Policy::Ask;
        assert!(!draft.edit.same(&draft.saved), "a change makes the draft dirty");
        // Editing the draft writes nothing.
        assert_eq!(files(co), before);
        apply(co, "wren", &draft.saved, &draft.edit, true).unwrap();
        assert_ne!(files(co), before);
        let now = Values::read(co, "wren").unwrap();
        assert_eq!(now.role, "Creative director");
        assert_eq!(now.soul, "# Wren\n\nWarm palettes.");
        assert_eq!(now.instructions, "Three rough directions first.");
        assert_eq!(now.reports_to, "fern");
        assert_eq!(now.max_tasks, 3);
        assert!(!now.may_propose_foxes);
        assert!(now.ask_before.contains("merge"));
        assert_eq!(now.monthly, "40.00");
        assert_eq!(now.browser.actions[0], Policy::Ask);
        // What was saved is the new snapshot: nothing left to save.
        draft.rebase(now);
        assert!(draft.edit.same(&draft.saved));
    }

    #[test]
    fn discard_restores_the_saved_values() {
        let tmp = company();
        let co = tmp.path();
        let saved = Values::read(co, "wren").unwrap();
        let mut draft = BotDraft::new(saved.clone());
        draft.edit.name = "Wrenna".into();
        draft.edit.connectors.insert("higgsfield".into());
        draft.edit.alert = Some(70);
        draft.edit.skills.clear();
        draft.discard();
        assert_eq!(draft.edit, saved);
        assert_eq!(Values::read(co, "wren").unwrap(), saved, "Discard writes nothing");
    }

    #[test]
    fn a_save_checks_before_it_writes() {
        let tmp = company();
        let co = tmp.path();
        let saved = Values::read(co, "wren").unwrap();
        let mut edit = saved.clone();
        edit.role = "lead".into();
        edit.monthly = "lots".into();
        assert!(apply(co, "wren", &saved, &edit, true).is_err());
        assert_eq!(Values::read(co, "wren").unwrap().role, "design", "nothing is written when an amount is wrong");
        edit.monthly = saved.monthly.clone();
        edit.name = "Fern".into();
        assert!(apply(co, "wren", &saved, &edit, true).is_err(), "another bot's name is refused");
    }

    #[test]
    fn spaces_and_how_an_amount_is_written_are_not_changes() {
        let saved = Values { name: "Wren".into(), monthly: "12.00".into(), ..Values::default() };
        let typed = Values { name: " Wren ".into(), monthly: "$12".into(), ..Values::default() };
        assert!(saved.same(&typed));
        assert!(!saved.same(&Values { monthly: "13".into(), ..typed }));
    }

    #[test]
    fn a_one_shot_action_keeps_the_drafts_changes() {
        let saved = Values { role: "design".into(), skills: ["tdd".to_string(), "review".to_string()].into(), ..Values::default() };
        let mut draft = BotDraft::new(saved.clone());
        draft.edit.role = "lead".into();
        draft.edit.skills.remove("review");
        // A skill was added from the library, and its name changed elsewhere.
        let fresh = Values {
            name: "Wren".into(),
            skills: ["tdd".to_string(), "review".to_string(), "research".to_string()].into(),
            ..saved
        };
        draft.rebase(fresh);
        assert_eq!(draft.edit.role, "lead");
        assert_eq!(draft.edit.name, "Wren");
        assert_eq!(draft.edit.skills, ["tdd".to_string(), "research".to_string()].into());
    }

    #[test]
    fn a_new_agent_clears_the_old_agents_model() {
        let tmp = company();
        let co = tmp.path();
        worker::set_model(co, "wren", "opus").unwrap();
        let saved = Values::read(co, "wren").unwrap();
        let mut edit = saved.clone();
        edit.agent = "codex".into();
        edit.model = String::new();
        apply(co, "wren", &saved, &edit, true).unwrap();
        let now = Values::read(co, "wren").unwrap();
        assert_eq!((now.agent.as_str(), now.model.as_str()), ("codex", ""));
    }

    /// Runs on Ollama saves with its tag, and back on the cloud with the agent's model.
    #[test]
    fn runs_on_is_saved_with_its_model() {
        use loomfox_core::ollama::RunsOn;
        let tmp = company();
        let co = tmp.path();
        let saved = Values::read(co, "wren").unwrap();
        assert_eq!(saved.runs_on, RunsOn::Cloud);
        let mut edit = saved.clone();
        edit.runs_on = RunsOn::Ollama;
        edit.model = "hf.co/a/b:Q4_K_M".into();
        apply(co, "wren", &saved, &edit, true).unwrap();
        let now = Values::read(co, "wren").unwrap();
        assert_eq!((now.runs_on, now.model.as_str()), (RunsOn::Ollama, "hf.co/a/b:Q4_K_M"));
        // A tag that could read as a flag is refused, and nothing changes.
        let mut bad = now.clone();
        bad.model = "-x".into();
        assert!(apply(co, "wren", &now, &bad, true).is_err());
        let mut back = now.clone();
        back.runs_on = RunsOn::Cloud;
        back.model = "opus".into();
        apply(co, "wren", &now, &back, true).unwrap();
        let now = Values::read(co, "wren").unwrap();
        assert_eq!((now.runs_on, now.model.as_str()), (RunsOn::Cloud, "opus"));
    }
}
