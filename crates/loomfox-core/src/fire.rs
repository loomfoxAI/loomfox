//! Firing a bot: it leaves the company, and one bot (or you) takes over what it had.
//!
//! [`holdings`] says what the bot has: open tasks, direct reports, workflow steps, and whether it
//! leads the company or a project. [`fire`] hands each of those to the successor, moves the
//! bot's folder (its skills, memory and history) to the Trash, and keeps a record of every change
//! in `fired/`. Nothing is deleted. Right after, [`undo`] (the toast's Undo) puts it all back
//! from that record, with no trust; after that the bot stays in the Trash and you hire again.
//! Stopping its sessions is the caller's.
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

/// A workflow step firing handed on, with what identifies it: undone only while the workflow
/// is as firing wrote it (`stamp`) and the step still reads the same.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepChange {
    pub workflow: String,
    pub ix: usize,
    pub title: String,
    #[serde(default)]
    pub rule: String,
    /// Who did it before.
    pub was: Who,
    /// Who firing made do it.
    pub now: Who,
    /// The workflow's `updated` after firing wrote it.
    pub stamp: String,
}

/// What [`fire`] did, kept in `fired/` (and in memory for [`undo`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fired {
    /// The company it was fired from: only that company can bring it back.
    pub company: PathBuf,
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
    /// It had the grant of all channel folders (`trust_folders`) when fired. Shown only:
    /// [`undo`] never gives it back.
    #[serde(default)]
    pub trust_folders: bool,
    /// The folders you let it work in one by one, taken back when it was fired. Shown only.
    #[serde(default)]
    pub grants: Vec<crate::folder_trust::FolderGrant>,
    /// The projects whose folders you let it work in (`trust_projects`). Shown only.
    #[serde(default)]
    pub trust_projects: Vec<String>,
    /// The folders whose access couldn't be taken back when it was fired (or a file that
    /// couldn't be read): you remove them in Settings › Access.
    #[serde(default)]
    pub revoke_failed: Vec<String>,
}

/// What [`undo`] couldn't put back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BroughtBack {
    /// Workflow steps changed since the firing, left as they are, by title.
    pub steps_left: Vec<String>,
    /// Its tasks that couldn't be given back to it, by short id.
    pub tasks_left: Vec<String>,
    /// The folder grants it had (all channel folders counts as one): it asks for them again.
    pub grants_dropped: usize,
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
/// reports to the new lead (when it led) or the successor, and moves its folder to `trash`. Its
/// folder grants are taken back, with the Claude Code trust in `claude_json` nothing else stands
/// behind; with no `claude_json` (no home folder) that counts as failed. Every change is kept in
/// `fired/` for [`undo`]. What couldn't be taken back doesn't stop the firing: it is in
/// `revoke_failed`, for the caller to say.
pub fn fire(company: &Company, id: &str, plan: &Plan, trash: &Path, claude_json: Option<&Path>) -> Result<Fired, String> {
    let held = check(company, id, plan)?;
    let dir = crate::fox::fox_dir(&company.path, id)?;
    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let foxes = company.foxes();
    let name = foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    let new_lead = if held.needs_new_lead() { plan.new_lead.clone() } else { None };
    let mut fired = Fired {
        company: company.path.clone(),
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

    let mut flows: Vec<&str> = held.steps.iter().map(|step| step.workflow.as_str()).collect();
    flows.dedup();
    for flow_id in flows {
        let Ok(flow) = workflow::load(&company.path, flow_id) else { continue };
        let mut changes: Vec<StepChange> = Vec::new();
        for step in held.steps.iter().filter(|step| step.workflow == flow_id) {
            let Some(found) = flow.steps.get(step.ix) else { continue };
            changes.push(StepChange {
                workflow: flow_id.to_string(),
                ix: step.ix,
                title: found.title.clone(),
                rule: found.rule.clone(),
                was: found.who.clone(),
                now: hand_on(&found.who, id, &plan.successor),
                stamp: String::new(),
            });
        }
        let pairs: Vec<(usize, Who)> = changes.iter().map(|change| (change.ix, change.now.clone())).collect();
        let written = workflow::set_steps_who(&company.path, flow_id, &pairs)?;
        for mut change in changes {
            change.stamp = written.updated.clone();
            fired.steps.push(change);
        }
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

    fired.trust_folders = foxes.iter().any(|fox| fox.id == id && fox.trust_folders);
    fired.grants = crate::folder_trust::folder_grants(&company.path).into_iter().filter(|grant| grant.bot == id).collect();
    fired.trust_projects = foxes.iter().find(|fox| fox.id == id).map(|fox| fox.trust_projects.clone()).unwrap_or_default();

    let taken: Vec<String> = crate::list_dir(trash).into_iter().map(|entry| entry.name).collect();
    let target = trash.join(crate::fox::unique_id(&format!("fox-{id}"), &taken));
    // Its record of a hire goes with it: only you bring it back ([`undo`]), whatever a bot
    // moves into its place.
    crate::kept::forget_hired(&company.path, id);
    if target.exists() || std::fs::rename(&dir, &target).is_err() {
        // Its folder couldn't move: it stays, and gets back what was handed on.
        crate::kept::note_hired(&company.path, id);
        hand_back(company, &fired);
        return Err(format!("Could not move {} to the Trash, so {} wasn't fired.", dir.display(), fired.name));
    }
    crate::kept::note_fired(&company.path, id, &target);
    fired.moved_to = target;
    // Its grants go with it. What couldn't be taken back is kept in the record and said.
    fired.revoke_failed = revoke_all(&company.path, id, &fired.grants, claude_json);
    // It is gone either way: a request of its that stays open can be set aside by hand.
    if let Err(error) = crate::approval::drop_access_requests(&company.path, id) {
        eprintln!("loomfox: could not close its access requests: {error}");
    }
    crate::activity::append(&company.path, &crate::activity::Event::new(crate::activity::verb::REMOVED).fox(Some(id)));
    // The record keeps its id taken; a failure to write it doesn't undo the firing.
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

/// Takes back every grant of bot `id` (gone from `foxes/`): its folder grants, the Claude Code
/// trust nothing else stands behind (`revoke_bot` on a bot that isn't there only sweeps), and
/// the project-folder entries that stood on it. Returns the folders it couldn't take back (all
/// it had, with no `claude_json`), or the ledger when that can't be read.
fn revoke_all(company: &Path, id: &str, grants: &[crate::folder_trust::FolderGrant], claude_json: Option<&Path>) -> Vec<String> {
    let mine: Vec<String> = match crate::folder_trust::ledger(company) {
        Ok(entries) => entries.into_iter().filter(|entry| entry.bots.iter().any(|bot| bot == id)).map(|entry| entry.folder).collect(),
        Err(error) => vec![error],
    };
    let mut failed: Vec<String> = Vec::new();
    // Its Always allow rules go too, for good: Undo doesn't bring them back.
    if let Err(error) = crate::approval::command_rules::drop_rules(company, id) {
        failed.push(error);
    }
    match claude_json {
        None => {
            // Claude Code's file can't be changed, but the grants and the ledger still let go of
            // it: what is left trusted shows in Settings › Access.
            failed.extend(grants.iter().map(|grant| grant.folder.clone()).chain(mine));
            if let Err(error) = crate::folder_trust::drop_grants(company, id) {
                failed.push(error);
            }
            if let Err(error) = crate::folder_trust::drop_from_ledger(company, id) {
                failed.push(error);
            }
        },
        Some(claude_json) => {
            for grant in grants {
                if crate::folder_trust::revoke_folder(company, id, &grant.folder, claude_json).is_err() {
                    failed.push(grant.folder.clone());
                }
            }
            if let Err(error) = crate::folder_trust::revoke_bot(company, id, claude_json) {
                if mine.is_empty() { failed.push(error) } else { failed.extend(mine) }
            }
            if let Err(folders) = crate::folder_trust::drop_from_projects(company, id, claude_json) {
                failed.extend(folders);
            }
            // Whatever is still recorded for it (a revoke that stopped early) goes too.
            for left in [crate::folder_trust::drop_grants(company, id), crate::folder_trust::drop_from_ledger(company, id)] {
                if let Err(error) = left {
                    failed.push(error);
                }
            }
        },
    }
    failed.sort();
    failed.dedup();
    failed
}

/// The ids of the bots fired from `company` with a record kept: a new bot can't take one while
/// its record is there, so a grant left behind never passes to a stranger with its name.
pub fn fired_ids(company: &Path) -> Vec<String> {
    crate::list_dir(&records(company))
        .into_iter()
        .filter(|entry| !entry.is_dir && entry.name.ends_with(".toml"))
        .filter_map(|entry| toml::from_str::<Fired>(&crate::read_regular(&entry.path)?).ok())
        .map(|fired| fired.id)
        .collect()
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

/// Its folder is a real folder, directly in `trash`, named as [`fire`] names it.
fn in_trash(fired: &Fired, trash: &Path) -> bool {
    let named = fired.moved_to.file_name().is_some_and(|name| name.to_string_lossy().starts_with("fox-"));
    let placed = fired.moved_to.parent() == Some(trash);
    let real = std::fs::symlink_metadata(&fired.moved_to).is_ok_and(|meta| meta.is_dir());
    named && placed && real && crate::fox::slug_or(&fired.id, "") == fired.id
}

/// Undoes [`fire`] right after, from `fired` as it returned: the folder comes back from `trash`,
/// its reports report to it again, and the tasks, workflow steps, projects and lead it handed on
/// come back (each one only while it is still where firing put it). No folder grant or trust
/// comes back: `trust_folders` and `trust_projects` are taken out of its `fox.toml` while it is
/// still in the Trash, and it stays there unless a fresh read shows both gone. It asks again
/// through the Allow card, as a new hire does. Refused for another company than the one it was
/// fired from, without its record in `fired/`, or when a bot has its id again.
pub fn undo(company: &Company, fired: &Fired, trash: &Path) -> Result<BroughtBack, String> {
    let kept = record_path(&company.path, fired).and_then(|path| crate::read_regular(&path)).and_then(|text| toml::from_str::<Fired>(&text).ok());
    if fired.company != company.path || kept.as_ref() != Some(fired) {
        return Err(format!("{} wasn't fired from {}.", fired.name, company.name));
    }
    if !in_trash(fired, trash) {
        return Err(format!("{}'s folder isn't in the Trash any more.", fired.name));
    }
    let home = company.path.join("foxes").join(&fired.id);
    if home.exists() {
        return Err(format!("There is a bot called {} again, so {} can't come back.", fired.id, fired.name));
    }
    // No Always allow rule may be left for its id when it comes back.
    let dropped = crate::approval::command_rules::drop_rules(&company.path, &fired.id);
    if dropped.is_err() || crate::approval::command_rules::rules(&company.path).iter().any(|rule| rule.fox == fired.id) {
        return Err(format!("{}'s Always allow rules couldn't be cleared, so they stay in the Trash.", fired.name));
    }
    // No grant or ledger entry may be left for its id when it comes back.
    let _ = crate::folder_trust::drop_grants(&company.path, &fired.id);
    let _ = crate::folder_trust::drop_from_ledger(&company.path, &fired.id);
    if !crate::folder_trust::holds_nothing(&company.path, &fired.id).unwrap_or(false) {
        return Err(format!("{}'s folder access couldn't be cleared, so they stay in the Trash.", fired.name));
    }
    let file = fired.moved_to.join("fox.toml");
    crate::fox::remove_top_level(&file, "trust_folders")?;
    crate::fox::remove_top_level(&file, "trust_projects")?;
    let table: toml::Table = crate::read_regular(&file)
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("{}'s fox.toml can't be read, so they stay in the Trash.", fired.name))?;
    if table.contains_key("trust_folders") || table.contains_key("trust_projects") {
        return Err(format!("{}'s folder access couldn't be cleared, so they stay in the Trash.", fired.name));
    }
    std::fs::rename(&fired.moved_to, &home).map_err(|error| format!("Could not bring {} back: {error}", fired.name))?;
    // Its folder comes back as the one it was on disk: nothing Loomfox kept for it counts again,
    // but you brought it back, so it is hired, if it is the very folder firing moved.
    crate::folder_trust::forget_bot(&company.path, &fired.id);
    if crate::kept::brought_back_as_fired(&company.path, &fired.id) {
        crate::kept::note_hired(&company.path, &fired.id);
    }
    let foxes = company.foxes();
    // Its own manager may have left since: then it reports to you.
    if let Some(fox) = foxes.iter().find(|fox| fox.id == fired.id)
        && manager_of(&foxes, fox) != fox.reports_to.trim()
    {
        let _ = crate::fox::set_reports_to(&company.path, &fired.id, GOD);
    }
    let mut back = hand_back(company, fired);
    back.grants_dropped = fired.grants.len() + usize::from(fired.trust_folders) + fired.trust_projects.len();
    if let Some(path) = record_path(&company.path, fired) {
        let _ = std::fs::remove_file(path);
    }
    crate::activity::append(&company.path, &crate::activity::Event::new(crate::activity::verb::HIRED).fox(Some(&fired.id)));
    Ok(back)
}

/// Puts back what [`fire`] handed on, each change only while it is still as firing left it:
/// its reports, open tasks, workflow steps, projects and the company's lead. Bot `fired.id`'s
/// folder must be in `foxes/`.
fn hand_back(company: &Company, fired: &Fired) -> BroughtBack {
    let mut back = BroughtBack::default();
    let foxes = company.foxes();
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
        if found.fox.as_deref() == successor
            && !matches!(found.status, TaskStatus::Done | TaskStatus::Discarded)
            && task::assign(project, &found, Some(&fired.id)).is_err()
        {
            back.tasks_left.push(found.id.clone().unwrap_or_else(|| found.key.clone()));
        }
    }
    // A step comes back only from a workflow nobody has saved since, and only while it reads
    // as firing left it: a step that is yours now is never taken from you otherwise.
    let mut flows: Vec<&str> = fired.steps.iter().map(|step| step.workflow.as_str()).collect();
    flows.dedup();
    for flow_id in flows {
        let changes: Vec<&StepChange> = fired.steps.iter().filter(|step| step.workflow == flow_id).collect();
        let flow = workflow::load(&company.path, flow_id).ok();
        let mut put: Vec<(usize, Who)> = Vec::new();
        for change in changes {
            let same = flow.as_ref().is_some_and(|flow| {
                flow.updated == change.stamp
                    && flow.steps.get(change.ix).is_some_and(|now| now.title == change.title && now.rule == change.rule && now.who == change.now)
            });
            if same {
                put.push((change.ix, change.was.clone()));
            } else {
                back.steps_left.push(change.title.clone());
            }
        }
        if !put.is_empty() && workflow::set_steps_who(&company.path, flow_id, &put).is_err() {
            back.steps_left.extend(fired.steps.iter().filter(|step| step.workflow == flow_id && put.iter().any(|(ix, _)| *ix == step.ix)).map(|step| step.title.clone()));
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
    back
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
        claude: PathBuf,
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
        let claude = dir.path().join(".claude.json");
        Setup { _dir: dir, company, project, trash, claude }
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

        let fired = fire(&s.company, "fern", &Plan { successor: "ivy".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        assert!(fired.moved_to.starts_with(&s.trash) && fired.moved_to.join("fox.toml").is_file(), "{:?}", fired.moved_to);
        assert!(!s.company.path.join("foxes/fern").exists());
        assert_eq!(owner(&s, &open).as_deref(), Some("ivy"));
        assert_eq!(reports_to(&s.company, "wren"), "ivy");
        let now = workflow::load(&s.company.path, &flow.id).unwrap();
        assert_eq!(now.steps[0].who, Who::Worker { id: "ivy".into() });
        assert_eq!(now.steps[1].who, Who::ByWhere { options: vec!["ivy".into(), "wren".into()], rule: "by where".into() });
        assert_eq!(now.steps[2].who, Who::You);
        assert_eq!(s.company.projects()[0].lead.as_deref(), Some("ivy"));
        assert_eq!(fired_ids(&s.company.path), ["fern"], "its record keeps its id taken");
    }

    #[test]
    fn firing_the_lead_needs_a_new_lead_who_takes_its_reports() {
        let s = setup(&[("reed", "CEO", GOD), ("mira", "Design", "reed"), ("fern", "Frontend", "reed")]);
        let held = holdings(&s.company, "reed").unwrap();
        assert!(held.leads_company && held.needs_new_lead());
        let refused = fire(&s.company, "reed", &Plan { successor: GOD.into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap_err();
        assert!(refused.contains("Choose who leads after Reed"), "{refused}");
        assert!(s.company.path.join("foxes/reed").is_dir(), "nothing changed");

        let plan = Plan { successor: "mira".into(), new_lead: Some("mira".into()) };
        fire(&s.company, "reed", &plan, &s.trash, Some(&s.claude)).unwrap();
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
        fire(&s.company, "reed", &plan, &s.trash, Some(&s.claude)).unwrap();
        assert!(crate::org::lines(&s.company.foxes()).values().all(|line| !line.broken()));
    }

    #[test]
    fn firing_the_last_bot_is_allowed_and_leaves_no_lead() {
        let s = setup(&[("reed", "CEO", GOD)]);
        crate::org::set_company_lead(&s.company.path, Some("reed")).unwrap();
        let open = task_for(&s, "Plan", "reed");
        let held = holdings(&s.company, "reed").unwrap();
        assert!(held.leads_company && !held.needs_new_lead());
        fire(&s.company, "reed", &Plan { successor: GOD.into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        assert!(s.company.foxes().is_empty());
        assert_eq!(crate::org::company_lead(&s.company.path), None);
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()), None);
        assert_eq!(owner(&s, &open), None, "back to you");
    }

    #[test]
    fn you_cant_take_workflow_steps_while_a_bot_could() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("wren", "Design", "reed")]);
        flow(&s);
        let refused = fire(&s.company, "fern", &Plan { successor: GOD.into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap_err();
        assert!(refused.contains("workflow steps"), "{refused}");
    }

    #[test]
    fn a_pending_hire_is_declined_not_fired() {
        let s = setup(&[("reed", "CEO", GOD)]);
        create_fox(&s.company.path, &NewFox { id: "pia".into(), name: "Pia".into(), reports_to: GOD.into(), pending: true, ..NewFox::default() })
            .unwrap();
        let refused = fire(&s.company, "pia", &Plan { successor: GOD.into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap_err();
        assert!(refused.contains("Decline the hire"), "{refused}");
    }

    #[test]
    fn undo_puts_everything_back() {
        let s = setup(&[("reed", "CEO", GOD), ("mira", "Design", "reed"), ("fern", "Frontend", "reed"), ("wren", "QA", "fern")]);
        let open = task_for(&s, "Plan", "reed");
        let flow = flow(&s);
        let plan = Plan { successor: "mira".into(), new_lead: Some("mira".into()) };
        let fired = fire(&s.company, "reed", &plan, &s.trash, Some(&s.claude)).unwrap();
        undo(&s.company, &fired, &s.trash).unwrap();
        assert!(s.company.path.join("foxes/reed/fox.toml").is_file());
        assert_eq!(reports_to(&s.company, "mira"), "reed");
        assert_eq!(reports_to(&s.company, "fern"), "reed");
        assert_eq!(owner(&s, &open).as_deref(), Some("reed"));
        assert_eq!(crate::org::company_lead(&s.company.path), None, "no lead was chosen before");
        assert_eq!(crate::org::lead_of(&s.company, &s.company.foxes()).as_deref(), Some("reed"));
        assert_eq!(workflow::load(&s.company.path, &flow.id).unwrap().steps[0].who, Who::Worker { id: "fern".into() }, "untouched");
        assert!(fired_ids(&s.company.path).is_empty(), "its record goes");
        // Twice: its folder is no longer in the Trash.
        assert!(undo(&s.company, &fired, &s.trash).is_err());
    }

    #[test]
    fn a_failed_move_leaves_everything_as_it_was() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("wren", "Design", "fern"), ("ivy", "QA", "reed")]);
        let open = task_for(&s, "Signup", "fern");
        let flow = flow(&s);
        crate::project::set_lead(&s.company.path, &s.project.id, Some("fern")).unwrap();
        crate::org::set_company_lead(&s.company.path, Some("fern")).unwrap();
        // The Trash's place is taken by a file: nothing can move there.
        std::fs::write(&s.trash, "not a folder").unwrap();
        let refused = fire(&s.company, "fern", &Plan { successor: "ivy".into(), new_lead: Some("ivy".into()) }, &s.trash, Some(&s.claude));
        assert!(refused.is_err());
        assert!(s.company.path.join("foxes/fern/fox.toml").is_file());
        assert_eq!(reports_to(&s.company, "wren"), "fern");
        assert_eq!(owner(&s, &open).as_deref(), Some("fern"));
        assert_eq!(workflow::load(&s.company.path, &flow.id).unwrap().steps[0].who, Who::Worker { id: "fern".into() });
        assert_eq!(s.company.projects()[0].lead.as_deref(), Some("fern"));
        assert_eq!(crate::org::company_lead(&s.company.path).as_deref(), Some("fern"));
    }

    #[test]
    fn firing_takes_back_its_grants_and_undo_gives_none_back() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("ivy", "QA", "reed")]);
        let folder = s.company.path.join("projects").join(&s.project.id);
        std::fs::write(&s.claude, "{\"projects\": {}}\n").unwrap();
        crate::folder_trust::grant_folder(&s.company.path, "fern", &folder, &s.claude, true).unwrap();
        crate::fox::set_trust_folders(&s.company.path, "fern", true).unwrap();
        // A project's folder trusted for Fern alone, and for Fern and Reed.
        let alone = s.company.path.join("projects").join(&s.project.id).join("tasks");
        std::fs::create_dir_all(&alone).unwrap();
        crate::fox::trust_project(&s.company.path, "fern", &s.project.id).unwrap();
        let scope = format!("project:{}", s.project.id);
        crate::folder_trust::trust_claude_for(&s.company.path, &["fern".to_string()], &scope, &s.claude, &alone).unwrap();
        assert!(crate::folder_trust::claude_trusted(&s.claude, &folder));
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        assert!(fired.trust_folders && fired.grants.len() == 1 && fired.trust_projects == vec![s.project.id.clone()]);
        assert!(!crate::folder_trust::claude_trusted(&s.claude, &alone), "a project entry that stood on it alone goes");
        assert!(crate::folder_trust::folder_grants(&s.company.path).is_empty(), "its grants go");
        assert!(!crate::folder_trust::claude_trusted(&s.claude, &folder), "and the trust nothing stands behind");
        // A new bot can't take its id while its record is kept.
        let new = NewFox { id: "fern".into(), name: "Fern Two".into(), reports_to: GOD.into(), ..NewFox::default() };
        assert!(create_fox(&s.company.path, &new).unwrap_err().contains("fired bot"));
        let named = NewFox { name: "Fern".into(), reports_to: GOD.into(), ..NewFox::default() };
        assert!(create_fox(&s.company.path, &named).unwrap().ends_with("fern-2"), "a free id instead");

        // Undone, it has no trust until you allow it again.
        let back = undo(&s.company, &fired, &s.trash).unwrap();
        assert_eq!(back.grants_dropped, 3);
        assert!(s.company.foxes().iter().any(|fox| fox.id == "fern" && fox.trust_projects.is_empty()), "trust_projects is cleared");
        assert!(crate::folder_trust::folder_grants(&s.company.path).is_empty());
        assert!(!crate::folder_trust::claude_trusted(&s.claude, &folder));
        assert!(s.company.foxes().iter().any(|fox| fox.id == "fern" && !fox.trust_folders), "its own fox.toml no longer says so");
        assert!(!crate::folder_trust::granted(&s.company, "fern", &folder));
    }

    #[test]
    fn firing_takes_back_its_always_allow_rules_and_undo_gives_none_back() {
        use crate::approval::command_rules::{add_rule, covers, rules};
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        let folder = s.company.path.join("projects").join(&s.project.id).to_string_lossy().into_owned();
        add_rule(&s.company.path, "fern", &folder, "date -u").unwrap();
        add_rule(&s.company.path, "reed", &folder, "date -u").unwrap();
        let date = serde_json::json!({"command": "date -u"});
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        assert!(fired.revoke_failed.is_empty(), "{:?}", fired.revoke_failed);
        assert!(!covers(&s.company.path, "fern", &folder, "Bash", &date));
        assert!(covers(&s.company.path, "reed", &folder, "Bash", &date), "another bot keeps its own");
        // One written for its id while it was gone is dropped before it comes back.
        add_rule(&s.company.path, "fern", &folder, "date -u").unwrap();
        undo(&s.company, &fired, &s.trash).unwrap();
        assert!(!covers(&s.company.path, "fern", &folder, "Bash", &date), "undo brings no rule back");
        assert_eq!(rules(&s.company.path).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_revoke_that_fails_is_said_and_the_firing_goes_on() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        use std::os::unix::fs::PermissionsExt;
        let folder = s.company.path.join("projects").join(&s.project.id);
        // Claude Code's file in a folder that can't be written to for now.
        let home = s.claude.parent().unwrap().join("locked");
        std::fs::create_dir_all(&home).unwrap();
        let claude = home.join(".claude.json");
        std::fs::write(&claude, "{\"projects\": {}}\n").unwrap();
        crate::fox::trust_project(&s.company.path, "fern", &s.project.id).unwrap();
        let scope = format!("project:{}", s.project.id);
        crate::folder_trust::trust_claude_for(&s.company.path, &["fern".to_string()], &scope, &claude, &folder).unwrap();
        let lock = |mode| std::fs::set_permissions(&home, std::fs::Permissions::from_mode(mode)).unwrap();
        lock(0o555);
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&claude)).unwrap();
        lock(0o755);
        let key = crate::platform::real_path(&folder).unwrap().to_string_lossy().into_owned();
        assert_eq!(fired.revoke_failed, [key], "the folder is named");
        assert!(!s.company.path.join("foxes/fern").exists(), "fired all the same");
        // Undo still gives it no trust.
        undo(&s.company, &fired, &s.trash).unwrap();
        assert!(s.company.foxes().iter().any(|fox| fox.id == "fern" && fox.trust_projects.is_empty() && !fox.trust_folders));
    }

    #[test]
    fn with_no_claude_code_file_every_folder_counts_as_not_taken_back() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        let folder = s.company.path.join("projects").join(&s.project.id);
        std::fs::write(&s.claude, "{\"projects\": {}}\n").unwrap();
        crate::folder_trust::grant_folder(&s.company.path, "fern", &folder, &s.claude, true).unwrap();
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, None).unwrap();
        assert_eq!(fired.revoke_failed.len(), 1, "{:?}", fired.revoke_failed);
        assert!(crate::folder_trust::claude_trusted(&s.claude, &folder), "nothing pretended");
        assert!(crate::folder_trust::folder_grants(&s.company.path).is_empty(), "its grant goes all the same");
        assert!(crate::folder_trust::holds_nothing(&s.company.path, "fern").unwrap());
        assert!(!crate::folder_trust::left_trusted(&s.company.path, &s.claude).is_empty(), "listed to remove by hand");
    }

    #[test]
    fn undo_refuses_while_a_grant_for_its_id_cant_be_cleared() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        // A grants file nobody can read: the id may still hold something.
        std::fs::write(s.company.path.join("folder-grants.json"), "not json").unwrap();
        assert!(undo(&s.company, &fired, &s.trash).unwrap_err().contains("stay in the Trash"));
        assert!(fired.moved_to.is_dir() && !s.company.path.join("foxes/fern").exists());
    }

    #[test]
    fn a_ledger_that_cant_be_read_is_said() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        std::fs::write(s.company.path.join(crate::folder_trust::LEDGER), "not json").unwrap();
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        assert!(!fired.revoke_failed.is_empty());
        assert_eq!(std::fs::read_to_string(s.company.path.join(crate::folder_trust::LEDGER)).unwrap(), "not json");
    }

    #[test]
    fn a_step_changed_since_is_left_and_said() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed"), ("wren", "Design", "reed")]);
        let flow = flow(&s);
        let fired = fire(&s.company, "fern", &Plan { successor: "wren".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        // You give the first step to yourself and move it: nothing may take it back.
        let mut now = workflow::load(&s.company.path, &flow.id).unwrap();
        now.steps.swap(0, 2);
        now.steps[2].who = Who::You;
        now.updated = "2099-01-01T00:00:00Z".into();
        std::fs::write(now.dir(&s.company.path).join("workflow.toml"), workflow::to_toml(&now).unwrap()).unwrap();
        let back = undo(&s.company, &fired, &s.trash).unwrap();
        assert_eq!(back.steps_left, vec!["Read feedback".to_string(), "Fix it".to_string()]);
        let after = workflow::load(&s.company.path, &flow.id).unwrap();
        assert_eq!(after.steps[2].who, Who::You);
        assert_eq!(after.steps[0].who, Who::You, "the Approve step, moved to the top, is untouched");
    }

    #[test]
    fn only_the_company_it_was_fired_from_can_undo() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        let fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        let other = crate::project::create_company(s.company.path.parent().unwrap().parent().unwrap(), "Other").unwrap();
        let other = Company::open(&other).unwrap();
        assert!(undo(&other, &fired, &s.trash).unwrap_err().contains("wasn't fired from"));
        // A record changed by hand isn't the one kept.
        let mut forged = fired.clone();
        forged.successor = GOD.into();
        assert!(undo(&s.company, &forged, &s.trash).is_err());
        assert!(!other.path.join("foxes/fern").exists() && fired.moved_to.is_dir());
    }

    #[test]
    fn a_record_pointing_outside_the_trash_is_ignored() {
        let s = setup(&[("reed", "CEO", GOD), ("fern", "Frontend", "reed")]);
        let mut fired = fire(&s.company, "fern", &Plan { successor: "reed".into(), new_lead: None }, &s.trash, Some(&s.claude)).unwrap();
        fired.moved_to = s.company.path.join("projects");
        assert!(undo(&s.company, &fired, &s.trash).is_err());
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
