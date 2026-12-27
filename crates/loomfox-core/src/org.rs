//! Reporting lines: every fox's `reports_to` is [`GOD`] (you, the top of the org chart) or
//! another fox's id. A line is broken when it names a fox that isn't there, when it is empty
//! (no manager), or when it goes round in a circle; a fox with a broken line can't be given
//! tasks or started until you choose who it reports to.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::fox::GOD;
use crate::task::{self, TaskStatus};
use crate::{Company, Fox};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Ok,
    /// `reports_to` is empty.
    NoManager,
    /// `reports_to` names a fox that isn't in the company.
    Missing(String),
    /// Following `reports_to` comes back to this fox.
    Cycle,
}

impl Line {
    pub fn broken(&self) -> bool {
        *self != Line::Ok
    }

    /// Why, in a few words, for the org chart card.
    pub fn label(&self) -> String {
        match self {
            Line::Ok => String::new(),
            Line::NoManager => "No manager".into(),
            Line::Missing(fox) => format!("Reports to {fox}, who isn't here"),
            Line::Cycle => "Reporting line goes in a circle".into(),
        }
    }
}

/// Each fox's line, by id.
pub fn lines(foxes: &[Fox]) -> HashMap<String, Line> {
    let to: HashMap<&str, &str> = foxes.iter().map(|fox| (fox.id.as_str(), fox.reports_to.trim())).collect();
    foxes
        .iter()
        .map(|fox| {
            let first = fox.reports_to.trim();
            let line = if first.is_empty() {
                Line::NoManager
            } else if first != GOD && !to.contains_key(first) {
                Line::Missing(first.to_string())
            } else {
                let mut seen = HashSet::from([fox.id.as_str()]);
                let mut at = first;
                loop {
                    if at == GOD || !to.contains_key(at) {
                        break Line::Ok;
                    }
                    if !seen.insert(at) {
                        break if at == fox.id { Line::Cycle } else { Line::Ok };
                    }
                    at = to[at];
                    if at == fox.id {
                        break Line::Cycle;
                    }
                }
            };
            (fox.id.clone(), line)
        })
        .collect()
}

/// Why `fox` can't be given a task or started, if it can't: a pending hire, a paused-at-budget
/// fox, or a broken reporting line. The sentence is what the app and the CLI show.
pub fn blocked(foxes: &[Fox], fox: &str) -> Option<String> {
    let found = foxes.iter().find(|f| f.id == fox)?;
    if found.pending {
        return Some(format!("{} is waiting for your approval to be hired; approve the hire first.", found.name));
    }
    if lines(foxes).get(fox).is_some_and(Line::broken) {
        return Some(format!("Choose who {} reports to first.", found.name));
    }
    None
}

/// The chart's tiers: each fox's depth below you (1 = reports to you). Broken lines sit on
/// their own at depth 1, so they are seen.
pub fn depths(foxes: &[Fox]) -> HashMap<String, usize> {
    let lines = lines(foxes);
    let to: HashMap<&str, &str> = foxes.iter().map(|fox| (fox.id.as_str(), fox.reports_to.trim())).collect();
    foxes
        .iter()
        .map(|fox| {
            let mut depth = 1;
            let mut at = fox.id.as_str();
            while lines.get(at).is_some_and(|line| !line.broken()) && to[at] != GOD && depth <= foxes.len() {
                at = to[at];
                depth += 1;
            }
            (fox.id.clone(), depth)
        })
        .collect()
}

/// Whether `to` is `id` or reports, up the chart, to `id`: making `id` report to `to` would close
/// a circle.
pub fn would_loop(foxes: &[Fox], id: &str, to: &str) -> bool {
    let up: HashMap<&str, &str> = foxes.iter().map(|fox| (fox.id.as_str(), fox.reports_to.trim())).collect();
    let mut seen = HashSet::new();
    let mut at = to;
    while at != GOD && !at.is_empty() && seen.insert(at) {
        if at == id {
            return true;
        }
        match up.get(at) {
            Some(next) => at = next,
            None => break,
        }
    }
    false
}

/// The company's chosen lead: `lead` in `company.toml` (Make lead), if one is set. Whether it
/// still names a hired bot is [`crate::channel::pick_lead`]'s to check.
pub fn company_lead(company: &Path) -> Option<String> {
    crate::read_toml_str(&company.join("company.toml"), "lead").map(|lead| lead.trim().to_string()).filter(|lead| !lead.is_empty())
}

/// Sets who leads the company (`lead` in `company.toml`), or clears it (None: the top bot, a
/// CEO first, leads). Only who answers and plans changes: nobody's role or manager does.
pub fn set_company_lead(company: &Path, lead: Option<&str>) -> Result<(), String> {
    let file = company.join("company.toml");
    match lead.map(str::trim).filter(|lead| !lead.is_empty()) {
        Some(lead) => {
            let dir = crate::fox::fox_dir(company, lead).map_err(|_| format!("There is no bot {lead}."))?;
            if dir.file_name().and_then(|id| id.to_str()).is_none_or(|id| crate::fox::waits_as_hire(company, id)) {
                return Err(format!("{lead} is waiting for your approval to be hired, so can't lead yet."));
            }
            crate::fox::set_top_level(&file, "lead", lead)
        },
        None => crate::fox::remove_top_level(&file, "lead"),
    }
}

/// The bot leading `company` now: its chosen lead, else its top bot, a CEO first (see
/// [`crate::channel::pick_lead`], with no project).
pub fn lead_of(company: &Company, foxes: &[Fox]) -> Option<String> {
    let bots: Vec<crate::channel::LeadBot> = foxes
        .iter()
        .map(|fox| crate::channel::LeadBot { id: &fox.id, role: fox.role.as_deref(), reports_to: &fox.reports_to, pending: fox.pending })
        .collect();
    crate::channel::pick_lead(None, company_lead(&company.path).as_deref(), &bots).map(str::to_string)
}

/// What [`remove`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// Who the removed worker reported to: [`GOD`] or a fox's id.
    pub manager: String,
    /// The workers who now report to `manager` instead.
    pub reports: Vec<String>,
    /// The open tasks handed to `manager`, as (project id, task key).
    pub tasks: Vec<(String, String)>,
    /// Where its folder went: the company archive, or the Trash.
    pub moved_to: PathBuf,
}

/// Takes worker `id` out of the company. Those who reported to it report to its manager; its
/// open tasks (not done or discarded) go to that manager (or back to you), keeping their folders
/// and branches. Its folder, with its skills and memory, moves to the company's
/// `archive/foxes/` when `keep`, else to `trash`. Stopping its sessions is the caller's.
pub fn remove(company: &Company, id: &str, keep: bool, trash: Option<&Path>) -> Result<Removed, String> {
    let dir = crate::fox::fox_dir(&company.path, id)?;
    let foxes = company.foxes();
    let fox = foxes.iter().find(|fox| fox.id == id).ok_or_else(|| format!("There is no bot {id}."))?;
    let up = fox.reports_to.trim();
    let manager = if up.is_empty() || up == id || (up != GOD && !foxes.iter().any(|other| other.id == up)) {
        GOD.to_string()
    } else {
        up.to_string()
    };
    let mut removed = Removed { manager: manager.clone(), ..Removed::default() };
    for other in foxes.iter().filter(|other| other.id != id && other.reports_to.trim() == id) {
        crate::fox::set_reports_to(&company.path, &other.id, &manager)?;
        removed.reports.push(other.id.clone());
    }
    let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
    let to = (manager != GOD).then_some(manager.as_str());
    for project in company.projects() {
        for open in task::list(&project, &ids, &|fox| fox.to_string()) {
            if open.fox.as_deref() != Some(id) || matches!(open.status, TaskStatus::Done | TaskStatus::Discarded) {
                continue;
            }
            if open.file.is_some() {
                task::assign(&project, &open, to)?;
                removed.tasks.push((project.id.clone(), open.key.clone()));
            }
        }
    }
    let (into, base) = match (keep, trash) {
        (false, Some(trash)) => (trash.to_path_buf(), format!("fox-{id}")),
        _ => (company.path.join("archive").join("foxes"), id.to_string()),
    };
    std::fs::create_dir_all(&into).map_err(|error| format!("{}: {error}", into.display()))?;
    let taken: Vec<String> = crate::list_dir(&into).into_iter().map(|entry| entry.name).collect();
    let target = into.join(crate::fox::unique_id(&base, &taken));
    crate::kept::forget_hired(&company.path, id);
    if let Err(error) = std::fs::rename(&dir, &target) {
        crate::kept::note_hired(&company.path, id);
        return Err(format!("Could not move {} to {}: {error}", dir.display(), into.display()));
    }
    removed.moved_to = target;
    // It is gone either way: a request of its that stays open can be set aside by hand.
    if let Err(error) = crate::approval::drop_access_requests(&company.path, id) {
        eprintln!("loomfox: could not close its access requests: {error}");
    }
    crate::activity::append(&company.path, &crate::activity::Event::new(crate::activity::verb::REMOVED).fox(Some(id)));
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_comes_back_round_is_a_loop() {
        let foxes = vec![fox("reed", GOD), fox("fern", "reed"), fox("wren", "fern")];
        assert!(would_loop(&foxes, "reed", "wren"));
        assert!(would_loop(&foxes, "fern", "fern"));
        assert!(!would_loop(&foxes, "wren", "reed"));
        assert!(!would_loop(&foxes, "fern", GOD));
    }

    fn fox(id: &str, to: &str) -> Fox {
        Fox { id: id.into(), name: id.into(), reports_to: to.into(), ..Fox::default() }
    }

    #[test]
    fn broken_lines() {
        let foxes = vec![
            fox("reed", GOD),
            fox("piper", "reed"),
            fox("wren", "piper"),
            fox("fern", ""),
            fox("ash", "ghost"),
            fox("a", "b"),
            fox("b", "a"),
            fox("c", "a"),
        ];
        let lines = lines(&foxes);
        assert_eq!(lines["reed"], Line::Ok);
        assert_eq!(lines["wren"], Line::Ok);
        assert_eq!(lines["fern"], Line::NoManager);
        assert_eq!(lines["ash"], Line::Missing("ghost".into()));
        assert_eq!(lines["a"], Line::Cycle);
        assert_eq!(lines["b"], Line::Cycle);
        // Reports to a fox in a circle, but is not in it itself.
        assert_eq!(lines["c"], Line::Ok);
        assert_eq!(blocked(&foxes, "fern").as_deref(), Some("Choose who fern reports to first."));
        assert_eq!(blocked(&foxes, "wren"), None);
        let depths = depths(&foxes);
        assert_eq!((depths["reed"], depths["piper"], depths["wren"], depths["fern"]), (1, 2, 3, 1));
    }

    #[test]
    fn pending_hires_are_blocked() {
        let foxes = vec![Fox { pending: true, ..fox("translator", "piper") }, fox("piper", GOD)];
        assert!(blocked(&foxes, "translator").unwrap().contains("waiting for your approval"));
    }
}
