//! Firing a bot: it leaves the company, and one bot (or you) takes over what it had.
//!
//! [`holdings`] says what the bot has: open tasks, direct reports, workflow steps, and whether it
//! leads the company or a project. [`fire`] hands each of those to the successor, moves the
//! bot's folder (its skills, memory and history) to the Trash, and keeps a record of every change
//! in `fired/` so [`bring_back`] can undo it all. Nothing is deleted. Stopping its sessions is
//! the caller's.
//!
//! Firing the bot that leads the company needs a new lead first (unless it is the last hired
//! bot): the new lead takes over its reports, and `lead` in `company.toml` names them.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fox::GOD;
use crate::task::{self, TaskStatus};
use crate::workflow::{self, Who};
use crate::{Company, Fox};

/// An open task (To do, Doing or Review) a bot owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTask {
    pub project: String,
    pub key: String,
    pub title: String,
    pub status: TaskStatus,
}

/// A workflow step a bot does, alone or as one of the bots it may go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRef {
    pub workflow: String,
    pub name: String,
    /// From 0.
    pub ix: usize,
}

/// What a bot has, as the Fire sheet lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Holdings {
    /// Who it reports to: [`GOD`] or a bot that is there.
    pub manager: String,
    pub tasks: Vec<OpenTask>,
    /// The bots reporting to it.
    pub reports: Vec<String>,
    pub steps: Vec<StepRef>,
    /// It leads the company now (chosen, or as the top bot).
    pub leads_company: bool,
    /// The projects naming it as their lead, by id.
    pub projects: Vec<String>,
    /// The other hired bots: who can take over or lead.
    pub others: Vec<String>,
}

impl Holdings {
    /// A new lead must be chosen before it goes: it leads, and someone else could.
    pub fn needs_new_lead(&self) -> bool {
        self.leads_company && !self.others.is_empty()
    }
}

/// Who takes over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// [`GOD`] (you) or a hired bot: gets its open tasks, workflow steps and projects.
    pub successor: String,
    /// Who leads the company after it; needed when it leads ([`Holdings::needs_new_lead`]).
    pub new_lead: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    pub project: String,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepChange {
    pub workflow: String,
    pub ix: usize,
    /// Who did it before.
    pub was: Who,
}

/// What [`fire`] did, kept in `fired/` so [`bring_back`] can put it back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fired {
    pub id: String,
    pub name: String,
    pub at: String,
    pub successor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_lead: Option<String>,
    /// Who its reports report to now, by report.
    #[serde(default)]
    pub reports: Vec<(String, String)>,
    #[serde(default)]
    pub tasks: Vec<TaskRef>,
    #[serde(default)]
    pub steps: Vec<StepChange>,
    /// The projects it led.
    #[serde(default)]
    pub projects: Vec<String>,
    /// `lead` in `company.toml` changed; this was it before (None: not set).
    #[serde(default)]
    pub lead_changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_was: Option<String>,
    /// Its folder, in the Trash.
    pub moved_to: PathBuf,
}

/// The folder of the company's fired-bot records.
fn records(company: &Path) -> PathBuf {
    company.join("fired")
}

/// What bot `id` has.
pub fn holdings(company: &Company, id: &str) -> Result<Holdings, String> {
    let foxes = company.foxes();
    let fox = foxes.iter().find(|fox| fox.id == id).ok_or_else(|| format!("There is no bot {id}."))?;
    let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let mut tasks = Vec::new();
    let mut projects = Vec::new();
    for project in company.projects().into_iter().filter(|project| !project.removed) {
        if project.lead.as_deref().map(str::trim) == Some(id) {
            projects.push(project.id.clone());
        }
        for open in task::list(&project, &ids, &|fox| fox.to_string()) {
            if open.fox.as_deref() == Some(id) && open.file.is_some() && !matches!(open.status, TaskStatus::Done | TaskStatus::Discarded) {
                tasks.push(OpenTask { project: project.id.clone(), key: open.key.clone(), title: open.title.clone(), status: open.status });
            }
        }
    }
    let mut steps = Vec::new();
    for flow in workflow::list(&company.path) {
        for (ix, step) in flow.steps.iter().enumerate() {
            if step.who.workers().contains(&id) {
                steps.push(StepRef { workflow: flow.id.clone(), name: flow.name.clone(), ix });
            }
        }
    }
    Ok(Holdings {
        manager: manager_of(&foxes, fox),
        tasks,
        reports: foxes.iter().filter(|other| other.id != id && other.reports_to.trim() == id).map(|other| other.id.clone()).collect(),
        steps,
        leads_company: crate::org::lead_of(company, &foxes).as_deref() == Some(id),
        projects,
        others: foxes.iter().filter(|other| other.id != id && !other.pending).map(|other| other.id.clone()).collect(),
    })
}

/// `fox`'s manager when that is you or a bot that is there; else you.
fn manager_of(foxes: &[Fox], fox: &Fox) -> String {
    let up = fox.reports_to.trim();
    if up.is_empty() || up == fox.id || (up != GOD && !foxes.iter().any(|other| other.id == up)) {
        GOD.to_string()
    } else {
        up.to_string()
    }
}

/// Why `plan` can't fire bot `id`, if it can't.
pub fn check(company: &Company, id: &str, plan: &Plan) -> Result<Holdings, String> {
    let foxes = company.foxes();
    let fox = foxes.iter().find(|fox| fox.id == id).ok_or_else(|| format!("There is no bot {id}."))?;
    if fox.pending {
        return Err(format!("{} is still waiting for your approval to be hired. Decline the hire instead.", fox.name));
    }
    let held = holdings(company, id)?;
    let name = |who: &str| foxes.iter().find(|fox| fox.id == who).map(|fox| fox.name.clone()).unwrap_or_else(|| who.to_string());
    if plan.successor != GOD && !held.others.contains(&plan.successor) {
        return Err(format!("{} can't take over: they aren't a hired bot here.", name(&plan.successor)));
    }
    if held.needs_new_lead() {
        match plan.new_lead.as_deref() {
            None => return Err(format!("{} leads this company. Choose who leads after {}.", fox.name, fox.name)),
            Some(lead) if !held.others.iter().any(|other| other == lead) => {
                return Err(format!("{} can't lead: they aren't a hired bot here.", name(lead)));
            },
            Some(_) => {},
        }
    }
    if plan.successor == GOD && !held.steps.is_empty() && !held.others.is_empty() {
        return Err(format!("Choose a bot to take over {}'s workflow steps.", fox.name));
    }
    Ok(held)
}

/// Fires bot `id`: hands its open tasks, workflow steps and projects to `plan.successor`, its
/// reports to the new lead (when it led) or the successor, and moves its folder to `trash`.
/// Every change is kept in `fired/` for [`bring_back`].
pub fn fire(company: &Company, id: &str, plan: &Plan, trash: &Path) -> Result<Fired, String> {
    let held = check(company, id, plan)?;
    let dir = crate::fox::fox_dir(&company.path, id)?;
    let foxes = company.foxes();
    let name = foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    let new_lead = if held.needs_new_lead() { plan.new_lead.clone() } else { None };
    let mut fired = Fired {
        id: id.to_string(),
        name,
        at: crate::time::now(),
        successor: plan.successor.clone(),
        new_lead: new_lead.clone(),
        ..Fired::default()
    };

    // Reports go to the new lead when it led, else to the successor. One that is itself the
    // heir moves up to the fired bot's manager first, so the others can't make a circle.
    let heir = new_lead.clone().unwrap_or_else(|| plan.successor.clone());
    let mut reports = held.reports.clone();
    if let Some(at) = reports.iter().position(|report| *report == heir) {
        reports.remove(at);
        crate::fox::set_reports_to(&company.path, &heir, &held.manager)?;
        fired.reports.push((heir.clone(), held.manager.clone()));
    }
    for report in reports {
        // Under the heir already (the heir reports up through it): its manager instead.
        let to = match crate::fox::set_reports_to(&company.path, &report, &heir) {
            Ok(()) => heir.clone(),
            Err(_) => {
                crate::fox::set_reports_to(&company.path, &report, &held.manager)?;
                held.manager.clone()
            },
        };
        fired.reports.push((report, to));
    }

    let to = (plan.successor != GOD).then_some(plan.successor.as_str());
    let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let projects = company.projects();
    for open in &held.tasks {
        let Some(project) = projects.iter().find(|project| project.id == open.project) else { continue };
        let Ok(found) = task::get(project, &ids, &open.key) else { continue };
        task::assign(project, &found, to)?;
        fired.tasks.push(TaskRef { project: open.project.clone(), key: open.key.clone() });
    }

    for step in &held.steps {
        let Ok(flow) = workflow::load(&company.path, &step.workflow) else { continue };
        let Some(was) = flow.steps.get(step.ix).map(|step| step.who.clone()) else { continue };
        workflow::set_step_who(&company.path, &step.workflow, step.ix, hand_on(&was, id, &plan.successor))?;
        fired.steps.push(StepChange { workflow: step.workflow.clone(), ix: step.ix, was });
    }

    for project in &held.projects {
        crate::project::set_lead(&company.path, project, to)?;
        fired.projects.push(project.clone());
    }

    let chosen = crate::org::company_lead(&company.path);
    if new_lead.is_some() || chosen.as_deref() == Some(id) {
        fired.lead_changed = true;
        fired.lead_was = chosen;
        crate::org::set_company_lead(&company.path, new_lead.as_deref())?;
    }

    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let taken: Vec<String> = crate::list_dir(trash).into_iter().map(|entry| entry.name).collect();
    let target = trash.join(crate::fox::unique_id(&format!("fox-{id}"), &taken));
    std::fs::rename(&dir, &target).map_err(|error| format!("Could not move {} to the Trash: {error}", dir.display()))?;
    fired.moved_to = target;
    crate::approval::drop_access_requests(&company.path, id);
    crate::activity::append(&company.path, &crate::activity::Event::new(crate::activity::verb::REMOVED).fox(Some(id)));
    // The record is what lets you bring it back; a failure to write it doesn't undo the firing.
    let _ = save_record(&company.path, &fired);
    Ok(fired)
}

/// `who` with `id` handed to `successor`: a step of its own goes to the successor (you: it
/// waits for your approval); one of several bots drops it, or swaps in the successor.
fn hand_on(who: &Who, id: &str, successor: &str) -> Who {
    match who {
        Who::Worker { id: was } if was == id => {
            if successor == GOD { Who::You } else { Who::Worker { id: successor.to_string() } }
        },
        Who::ByWhere { options, rule } => {
            let mut next: Vec<String> = Vec::new();
            for option in options {
                let option = if option == id { successor } else { option.as_str() };
                if option != GOD && !next.iter().any(|seen| seen == option) {
                    next.push(option.to_string());
                }
            }
            match next.len() {
                0 => Who::You,
                1 => Who::Worker { id: next.remove(0) },
                _ => Who::ByWhere { options: next, rule: rule.clone() },
            }
        },
        other => other.clone(),
    }
}

fn record_path(company: &Path, fired: &Fired) -> Option<PathBuf> {
    let file = fired.moved_to.file_name()?.to_string_lossy().into_owned();
    Some(records(company).join(format!("{file}.toml")))
}

fn save_record(company: &Path, fired: &Fired) -> Result<(), String> {
    let path = record_path(company, fired).ok_or("No record name.")?;
    std::fs::create_dir_all(records(company)).map_err(|error| error.to_string())?;
    let text = toml::to_string(fired).map_err(|error| error.to_string())?;
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// The bots fired from `company` whose folders are still in `trash`, newest first.
pub fn list_fired(company: &Path, trash: &Path) -> Vec<Fired> {
    let mut out: Vec<Fired> = crate::list_dir(&records(company))
        .into_iter()
        .filter(|entry| !entry.is_dir && entry.name.ends_with(".toml"))
        .filter_map(|entry| toml::from_str::<Fired>(&crate::read_regular(&entry.path)?).ok())
        .filter(|fired| in_trash(fired, trash))
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
}

/// Its folder is a real folder, directly in `trash`, named as [`fire`] names it.
fn in_trash(fired: &Fired, trash: &Path) -> bool {
    let named = fired.moved_to.file_name().is_some_and(|name| name.to_string_lossy().starts_with("fox-"));
    let placed = fired.moved_to.parent() == Some(trash);
    let real = std::fs::symlink_metadata(&fired.moved_to).is_ok_and(|meta| meta.is_dir());
    named && placed && real && crate::fox::slug_or(&fired.id, "") == fired.id
}

/// Brings a fired bot back from `trash`, as it was: its folder returns, its reports report to it
/// again, and the tasks, workflow steps, projects and lead it handed on come back (each one only
/// while it is still where firing put it). Refused when a bot has its id again.
pub fn bring_back(company: &Company, fired: &Fired, trash: &Path) -> Result<(), String> {
    if !in_trash(fired, trash) {
        return Err(format!("{}'s folder isn't in the Trash any more.", fired.name));
    }
    let home = company.path.join("foxes").join(&fired.id);
    if home.exists() {
        return Err(format!("There is a bot called {} again, so {} can't come back.", fired.id, fired.name));
    }
    std::fs::rename(&fired.moved_to, &home).map_err(|error| format!("Could not bring {} back: {error}", fired.name))?;
    let foxes = company.foxes();
    // Its own manager may have left since: then it reports to you.
    if let Some(fox) = foxes.iter().find(|fox| fox.id == fired.id)
        && manager_of(&foxes, fox) != fox.reports_to.trim()
    {
        let _ = crate::fox::set_reports_to(&company.path, &fired.id, GOD);
    }
    for (report, to) in &fired.reports {
        if foxes.iter().any(|fox| fox.id == *report && fox.reports_to.trim() == to) {
            let _ = crate::fox::set_reports_to(&company.path, report, &fired.id);
        }
    }
    let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let projects = company.projects();
    let successor = (fired.successor != GOD).then_some(fired.successor.as_str());
    for open in &fired.tasks {
        let Some(project) = projects.iter().find(|project| project.id == open.project) else { continue };
        let Ok(found) = task::get(project, &ids, &open.key) else { continue };
        if found.fox.as_deref() == successor && !matches!(found.status, TaskStatus::Done | TaskStatus::Discarded) {
            let _ = task::assign(project, &found, Some(&fired.id));
        }
    }
    for step in &fired.steps {
        let Ok(flow) = workflow::load(&company.path, &step.workflow) else { continue };
        if flow.steps.get(step.ix).is_some_and(|now| now.who == hand_on(&step.was, &fired.id, &fired.successor)) {
            let _ = workflow::set_step_who(&company.path, &step.workflow, step.ix, step.was.clone());
        }
    }
    for id in &fired.projects {
        if projects.iter().any(|project| project.id == *id && project.lead.as_deref() == successor) {
            let _ = crate::project::set_lead(&company.path, id, Some(&fired.id));
        }
    }
    if fired.lead_changed && crate::org::company_lead(&company.path) == fired.new_lead {
        let _ = crate::org::set_company_lead(&company.path, fired.lead_was.as_deref());
    }
    if let Some(path) = record_path(&company.path, fired) {
        let _ = std::fs::remove_file(path);
    }
    crate::activity::append(&company.path, &crate::activity::Event::new(crate::activity::verb::HIRED).fox(Some(&fired.id)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fox::{NewFox, create_fox};
    use crate::project::{NewProject, ProjectKind, Source, create_project};
    use crate::task::NewTask;
    use crate::workflow::{Step, Workflow};

    struct Setup {
        _dir: tempfile::TempDir,
        company: Company,
        project: crate::Project,
        trash: PathBuf,
    }

    fn setup(team: &[(&str, &str, &str)]) -> Setup {
        let (dir, path) = crate::project::tests::company();
        let company = Company::open(&path).unwrap();
        for (id, role, to) in team {
            let new = NewFox { id: (*id).into(), name: capital(id), role: (*role).into(), reports_to: (*to).into(), ..NewFox::default() };
            create_fox(&path, &new).unwrap();
        }
        let new = NewProject { name: "Site".into(), kind: ProjectKind::Folder, source: Source::Empty, lead: None, trust_hooks: false };
        let project = create_project(&path, &new, &mut |_| {}).unwrap();
        let trash = dir.path().join("Trash");
        Setup { _dir: dir, company, project, trash }
    }

    fn capital(id: &str) -> String {
        let mut name = id.to_string();
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        name
    }

    fn reports_to(company: &Company, id: &str) -> String {
        company.foxes().into_iter().find(|fox| fox.id == id).unwrap().reports_to
    }

    fn task_for(s: &Setup, title: &str, fox: &str) -> String {
        task::create(&s.project, &NewTask { title: title.into(), fox: Some(fox.into()), ..NewTask::default() }).unwrap().key
    }

    fn owner(s: &Setup, key: &str) -> Option<String> {
        let ids: Vec<String> = s.company.foxes().into_iter().map(|fox| fox.id).collect();
        task::get(&s.project, &ids, key).unwrap().fox
    }

    fn flow(s: &Setup) -> Workflow {
        let step = |title: &str, who: Who| Step { title: title.into(), rule: String::new(), who };
        let workflow = Workflow {
            name: "Weekly fix".into(),
            budget_per_run: 5.0,
            steps: vec![
                step("Read feedback", Who::Worker { id: "fern".into() }),
                step("Fix it", Who::ByWhere { options: vec!["fern".into(), "wren".into()], rule: "by where".into() }),
                step("Approve", Who::You),
            ],
            ..Workflow::default()
        };
        workflow::create(&s.company, &workflow).unwrap()
    }

    #[test]
    fn firing_moves_the_folder_to_the_trash_and_hands_on_tasks_reports_and_steps() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("wren", "Design", "fern"), ("ivy", "QA", "reed")]);
        let open = task_for(&s, "Signup", "fern");
        let flow = flow(&s);
        crate::project::set_lead(&s.company.path, &s.project.id, Some("fern")).unwrap();
        let held = holdings(&s.company, "fern").unwrap();
        assert_eq!((held.tasks.len(), held.reports.clone(), held.steps.len(), held.leads_company), (1, vec!["wren".to_string()], 2, false));
        assert_eq!(held.projects, vec![s.project.id.clone()]);
        assert_eq!(held.manager, "reed");

        let fired = fire(&s.company, "fern", &Plan { successor: "ivy".into(), new_lead: None }, &s.trash).unwrap();
        assert!(fired.moved_to.starts_with(&s.trash) && fired.moved_to.join("fox.toml").is_file(), "{:?}", fired.moved_to);
        assert!(!s.company.path.join("foxes/fern").exists());
        assert_eq!(owner(&s, &open).as_deref(), Some("ivy"));
        assert_eq!(reports_to(&s.company, "wren"), "ivy");
        let now = workflow::load(&s.company.path, &flow.id).unwrap();
        assert_eq!(now.steps[0].who, Who::Worker { id: "ivy".into() });
        assert_eq!(now.steps[1].who, Who::ByWhere { options: vec!["ivy".into(), "wren".into()], rule: "by where".into() });
        assert_eq!(now.steps[2].who, Who::You);
        assert_eq!(s.company.projects()[0].lead.as_deref(), Some("ivy"));
        assert_eq!(list_fired(&s.company.path, &s.trash).len(), 1, "kept to bring back");
    }

    #[test]
    fn firing_the_lead_needs_a_new_lead_who_takes_its_reports() {
        let s = setup(&[("reed", "CEO", GOD), ("mira", "Design", "reed"), ("fern", "Frontend", "reed")]);
        let held = holdings(&s.company, "reed").unwrap();
        assert!(held.leads_company && held.needs_new_lead());
        let refused = fire(&s.company, "reed", &Plan { successor: GOD.into(), new_lead: None }, &s.trash).unwrap_err();
        assert!(refused.contains("Choose who leads after Reed"), "{refused}");
        assert!(s.company.path.join("foxes/reed").is_dir(), "nothing changed");

        let plan = Plan { successor: "mira".into(), new_lead: Some("mira".into()) };
        fire(&s.company, "reed", &plan, &s.trash).unwrap();
        assert_eq!(reports_to(&s.company, "mira"), GOD, "the new lead, one of its reports, moves up first");
        assert_eq!(reports_to(&s.company, "fern"), "mira");
        assert_eq!(crate::org::company_lead(&s.company.path).as_deref(), Some("mira"));
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()).as_deref(), Some("mira"), "Mira leads though not CEO");
    }

    #[test]
    fn a_heir_below_a_report_doesnt_make_a_circle() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("wren", "Design", "fern")]);
        // Wren takes over from Reed; Fern (above Wren) can't report to Wren, so goes to you.
        let plan = Plan { successor: "wren".into(), new_lead: Some("wren".into()) };
        fire(&s.company, "reed", &plan, &s.trash).unwrap();
        assert!(crate::org::lines(&s.company.foxes()).values().all(|line| !line.broken()));
    }

    #[test]
    fn firing_the_last_bot_is_allowed_and_leaves_no_lead() {
        let s = setup(&[("reed", "CEO", GOD)]);
        crate::org::set_company_lead(&s.company.path, Some("reed")).unwrap();
        let open = task_for(&s, "Plan", "reed");
        let held = holdings(&s.company, "reed").unwrap();
        assert!(held.leads_company && !held.needs_new_lead());
        fire(&s.company, "reed", &Plan { successor: GOD.into(), new_lead: None }, &s.trash).unwrap();
        assert!(s.company.foxes().is_empty());
        assert_eq!(crate::org::company_lead(&s.company.path), None);
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()), None);
        assert_eq!(owner(&s, &open), None, "back to you");
    }

    #[test]
    fn you_cant_take_workflow_steps_while_a_bot_could() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("wren", "Design", "reed")]);
        flow(&s);
        let refused = fire(&s.company, "fern", &Plan { successor: GOD.into(), new_lead: None }, &s.trash).unwrap_err();
        assert!(refused.contains("workflow steps"), "{refused}");
    }

    #[test]
    fn a_pending_hire_is_declined_not_fired() {
        let s = setup(&[("reed", "CEO", GOD)]);
        create_fox(&s.company.path, &NewFox { id: "pia".into(), name: "Pia".into(), reports_to: GOD.into(), pending: true, ..NewFox::default() })
            .unwrap();
        let refused = fire(&s.company, "pia", &Plan { successor: GOD.into(), new_lead: None }, &s.trash).unwrap_err();
        assert!(refused.contains("Decline the hire"), "{refused}");
    }

    #[test]
    fn bringing_back_undoes_the_firing() {
        let s = setup(&[("reed", "CEO", GOD), ("mira", "Design", "reed"), ("fern", "Frontend", "reed"), ("wren", "QA", "fern")]);
        let open = task_for(&s, "Plan", "reed");
        let flow = flow(&s);
        let plan = Plan { successor: "mira".into(), new_lead: Some("mira".into()) };
        let fired = fire(&s.company, "reed", &plan, &s.trash).unwrap();
        bring_back(&s.company, &fired, &s.trash).unwrap();
        assert!(s.company.path.join("foxes/reed/fox.toml").is_file());
        assert_eq!(reports_to(&s.company, "mira"), "reed");
        assert_eq!(reports_to(&s.company, "fern"), "reed");
        assert_eq!(owner(&s, &open).as_deref(), Some("reed"));
        assert_eq!(crate::org::company_lead(&s.company.path), None, "no lead was chosen before");
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()).as_deref(), Some("reed"));
        assert_eq!(workflow::load(&s.company.path, &flow.id).unwrap().steps[0].who, Who::Worker { id: "fern".into() }, "untouched");
        assert!(list_fired(&s.company.path, &s.trash).is_empty(), "its record goes");
        // Twice: its folder is no longer in the Trash.
        assert!(bring_back(&s.company, &fired, &s.trash).is_err());
    }

    #[test]
    fn a_record_pointing_outside_the_trash_is_ignored() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        let mut fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash).unwrap();
        fired.moved_to = s.company.path.join("projects");
        assert!(bring_back(&s.company, &fired, &s.trash).is_err());
        assert!(s.company.path.join("projects").is_dir());
    }

    #[test]
    fn the_chosen_lead_wins_and_a_project_lead_still_wins_over_it() {
        let s = setup(&[("reed", "CEO", GOD), ("mira", "Design", "reed"), ("fern", "Frontend", "reed")]);
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()).as_deref(), Some("reed"));
        crate::org::set_company_lead(&s.company.path, Some("mira")).unwrap();
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()).as_deref(), Some("mira"));
        assert_eq!(reports_to(&s.company, "reed"), GOD, "making a lead changes nobody's manager");
        crate::project::set_lead(&s.company.path, &s.project.id, Some("fern")).unwrap();
        let channel = crate::channel::Channel { project: Some(s.project.id.clone()), ..crate::channel::Channel::default() };
        assert_eq!(crate::channel::lead(&s.company, &channel).map(|fox| fox.id).as_deref(), Some("fern"));
        let company_channel = crate::channel::Channel::default();
        assert_eq!(crate::channel::lead(&s.company, &company_channel).map(|fox| fox.id).as_deref(), Some("mira"));
        assert!(crate::org::set_company_lead(&s.company.path, Some("ghost")).is_err());
    }
}
