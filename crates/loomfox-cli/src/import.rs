//! `loomfox import`: the projects you already have, brought into the company where they are
//! ([`loomfox_core::import`]).

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::context::{self, Global};
use crate::{Out, Result};
use loomfox_core::import::{self, FoundProject, Roots, Scan};

pub fn import(global: &Global, from: &str, dir: Option<PathBuf>, pick: &[String], sessions: bool, dry_run: bool) -> Result<Out> {
    let here = context::company(global)?;
    let roots = Roots::real().ok_or("Loomfox can't tell your home folder.")?;
    let (source, found, note) = if from == "folders" {
        let dir = dir.unwrap_or_else(|| roots.home.join("code"));
        if !dir.is_dir() {
            return Err(format!("{} isn't a folder.", dir.display()).into());
        }
        (format!("{}", dir.display()), import::scan_folders(&dir), None)
    } else {
        let importer = import::importer(from).ok_or_else(|| {
            let known: Vec<&str> = import::importers().iter().map(|importer| importer.id()).collect();
            format!("{from} isn't an app Loomfox imports from. Try folders, {}.", known.join(", "))
        })?;
        match importer.scan(&roots)? {
            Scan::NotFound => {
                return Err(format!("{} isn't on this Mac: nothing is added from an app Loomfox can't find.", importer.name()).into());
            },
            Scan::Found { projects, note } => (importer.name().to_string(), projects, note),
        }
    };
    let picked: Vec<FoundProject> = found
        .into_iter()
        .filter(|project| {
            pick.is_empty() || pick.iter().any(|want| project.name == *want || project.path == std::path::Path::new(want))
        })
        .collect();
    let company = &here.company.path;
    if dry_run {
        let mut text = String::new();
        let mut items = Vec::new();
        for project in &picked {
            let already = import::already(company, &project.path);
            let what = match &already {
                Some(name) => format!("already the project {name}"),
                None if !project.repo => "a folder, not a git repo".to_string(),
                None => format!("{} · {} worktrees", project.branch.as_deref().unwrap_or("no branch"), project.worktrees.len()),
            };
            let waiting = if sessions { project.sessions.len() } else { 0 };
            text.push_str(&format!("{:<28} {what} · {waiting} sessions\n", project.name));
            items.push(json!({
                "name": project.name,
                "path": project.path,
                "repo": project.repo,
                "branch": project.branch,
                "worktrees": project.worktrees.len(),
                "sessions": waiting,
                "already": already,
            }));
        }
        if let Some(note) = &note {
            text.push_str(&format!("{note}\n"));
        }
        text.push_str(&format!("{} found in {source}. Nothing was added (--dry-run).", picked.len()));
        return Ok(Out::new(text, json!({ "from": source, "found": items, "note": note, "dry_run": true })));
    }
    let outcome = import::import(company, &picked, sessions, &source);
    let mut text = String::new();
    for made in &outcome.imported {
        text.push_str(&format!(
            "{} ({}) linked at {} · {} worktrees · {} sessions ready to resume\n",
            made.name,
            made.id,
            made.path.display(),
            made.worktrees,
            made.sessions
        ));
    }
    for (path, name) in &outcome.already {
        text.push_str(&format!("{} is already the project {name}\n", path.display()));
    }
    for (path, why) in &outcome.failed {
        text.push_str(&format!("{}: {why}\n", path.display()));
    }
    let count = outcome.imported.len();
    text.push_str(&format!("{count} {} imported from {source}.", if count == 1 { "project" } else { "projects" }));
    let failed: Vec<Value> = outcome.failed.iter().map(|(path, why)| json!({ "path": path, "error": why })).collect();
    let already: Vec<Value> = outcome.already.iter().map(|(path, name)| json!({ "path": path, "project": name })).collect();
    Ok(Out::new(text, json!({ "from": source, "imported": outcome.imported, "already": already, "failed": failed })))
}
