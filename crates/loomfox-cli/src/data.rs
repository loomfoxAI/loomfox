//! Companies, projects, foxes and tasks: straight on the Loomfox folder, through loomfox-core,
//! the same code the app runs.

use loomfox_core::platform::RealPath;
use std::io::Read;
use std::path::{Path, PathBuf};

use loomfox_core::project::{self, NewProject, ProjectKind, Source};
use loomfox_core::task::{self, NewTask, Task, TaskError, TaskStatus};
use loomfox_core::{Project, fox};
use serde_json::{Value, json};

use crate::cli::{CompanyCommand, CompanySkillCommand, FoxCommand, KindArg, ProjectCommand, StatusArg, TaskCommand, WorkerSkillCommand};
use crate::context::{self, Global, Here};
use crate::{Fail, Out, Result};

use loomfox_core::portraits::SAMPLES;

fn status_of(arg: StatusArg) -> TaskStatus {
    match arg {
        StatusArg::Todo => TaskStatus::Todo,
        StatusArg::Doing => TaskStatus::Doing,
        StatusArg::Review => TaskStatus::Review,
        StatusArg::Done => TaskStatus::Done,
        StatusArg::Discarded => TaskStatus::Discarded,
    }
}

// Companies.

pub fn company(global: &Global, command: CompanyCommand) -> Result<Out> {
    match command {
        CompanyCommand::List => {
            let root = context::root()?;
            let current = context::company(global).ok().map(|here| here.company.path);
            let all = context::companies(&root);
            let mut text = String::new();
            let mut items = Vec::new();
            for here in &all {
                let mark = if Some(&here.company.path) == current.as_ref() { "*" } else { " " };
                let projects = here.company.projects().len();
                let foxes = here.foxes().len();
                text.push_str(&format!(
                    "{mark} {:<20} {}  ({projects} projects, {foxes} bots)\n",
                    here.company.id, here.company.name
                ));
                items.push(json!({
                    "id": here.company.id,
                    "name": here.company.name,
                    "path": here.company.path,
                    "projects": projects,
                    "foxes": foxes,
                    "workers": foxes,
                    "current": Some(&here.company.path) == current.as_ref(),
                }));
            }
            if all.is_empty() {
                text = format!("No companies in {}.", root.display());
            }
            Ok(Out::new(text, Value::Array(items)))
        },
        CompanyCommand::Skill { command } => {
            let here = context::company(global)?;
            match command {
                CompanySkillCommand::Add { names, copy, channel } => {
                    crate::skill::change(&here, crate::skill::Target::Company, &names, true, copy, channel)
                },
                CompanySkillCommand::Remove { names, channel } => {
                    crate::skill::change(&here, crate::skill::Target::Company, &names, false, false, channel)
                },
            }
        },
        CompanyCommand::Show { company } => {
            let here = match company {
                Some(name) => context::company_named(Some(&name))?,
                None => context::company(global)?,
            };
            let projects: Vec<Value> = here.company.projects().iter().map(project_json).collect();
            let foxes: Vec<Value> = here.foxes().iter().map(|fox| fox_json(&here, fox)).collect();
            let mut text =
                format!("{} ({})\n{}\n\nProjects\n", here.company.name, here.company.id, here.company.path.display());
            for project in here.company.projects() {
                text.push_str(&format!("  {:<20} {} · {}\n", project.id, project.name, project.kind.as_str()));
            }
            text.push_str("\nFoxes\n");
            for fox in here.foxes() {
                text.push_str(&format!(
                    "  {:<20} {}{}\n",
                    fox.id,
                    fox.name,
                    fox.role.map(|r| format!(" · {r}")).unwrap_or_default()
                ));
            }
            Ok(Out::new(
                text,
                json!({
                    "id": here.company.id,
                    "name": here.company.name,
                    "path": here.company.path,
                    "projects": projects,
                    "foxes": foxes,
                    "workers": foxes,
                }),
            ))
        },
    }
}

// Projects.

fn project_json(project: &Project) -> Value {
    json!({
        "id": project.id,
        "name": project.name,
        "kind": project.kind.as_str(),
        "lead": project.lead,
        "path": project.path,
        "repo": project.repo(),
        "git_trusted": project.repo().is_some_and(|repo| loomfox_core::git::trusted(&repo)),
        "hidden": project.hidden,
        "land_on_main": loomfox_core::land::turned_on(project).is_some(),
    })
}

pub fn project(global: &Global, command: ProjectCommand) -> Result<Out> {
    let here = context::company(global)?;
    match command {
        ProjectCommand::List => {
            let ids = here.fox_ids();
            let mut text = String::new();
            let mut items = Vec::new();
            for project in here.company.projects() {
                let tasks = task::list(&project, &ids, &|id| here.fox_name(id));
                let open = tasks
                    .iter()
                    .filter(|task| !matches!(task.status, TaskStatus::Done | TaskStatus::Discarded))
                    .count();
                text.push_str(&format!(
                    "{:<20} {:<24} {:<7} {open} open tasks\n",
                    project.id,
                    project.name,
                    project.kind.as_str()
                ));
                let mut item = project_json(&project);
                item["open_tasks"] = open.into();
                items.push(item);
            }
            Ok(Out::new(text, Value::Array(items)))
        },
        ProjectCommand::Show { project } => {
            let project = here.project(&project)?;
            let ids = here.fox_ids();
            let tasks = task::list(&project, &ids, &|id| here.fox_name(id));
            let mut text = format!("{} ({}) · {}\n", project.name, project.id, project.kind.as_str());
            if let Some(repo) = project.repo() {
                text.push_str(&format!("Repository: {}\n", repo.display()));
                if !loomfox_core::git::trusted(&repo) {
                    text.push_str(&format!(
                        "The repository's own hooks and filters are off. To let them run: loomfox project trust {}\n",
                        project.id
                    ));
                }
            }
            if let Some(lead) = &project.lead {
                text.push_str(&format!("Lead: {}\n", here.fox_name(lead)));
            }
            text.push('\n');
            text.push_str(&task_table(&here, &tasks));
            let mut value = project_json(&project);
            value["tasks"] = tasks.iter().map(|task| task_json(&here, task)).collect();
            Ok(Out::new(text, value))
        },
        ProjectCommand::Create { name, kind, init: _, clone, path, trust_hooks } => {
            if trust_hooks {
                crate::approval::refuse_agents(TRUST_IS_YOURS)?;
            }
            if trust_hooks && clone.is_none() && path.is_none() {
                return Err("--trust-hooks is for a repository you clone (--clone) or add (--path); a new one is \
                            Loomfox's own and always runs its hooks."
                    .into());
            }
            let path = path.map(|path| absolute(&path)).transpose()?;
            // A folder that already is a project stays the one project, as in the app.
            if let Some(taken) = path.as_deref().and_then(|path| project::linked_to(&here.company.path, path)) {
                let folder = path.as_deref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                return Err(format!("{folder} is already the project {} ({}).", taken.name, taken.id).into());
            }
            // Named for its folder or repository when --name is left off.
            let name = match name {
                Some(name) => name,
                None => {
                    let base = match (&clone, &path) {
                        (Some(url), _) => repo_name(url),
                        (None, Some(path)) => path.file_name().map(|name| name.to_string_lossy().into_owned()),
                        (None, None) => None,
                    }
                    .ok_or("Name the project with --name (it can be left off with --path or --clone).")?;
                    project::free_name(&base, &project::listed(&here.company.path))
                },
            };
            let kind = match kind {
                Some(KindArg::Code) => ProjectKind::Code,
                Some(KindArg::Folder) => ProjectKind::Folder,
                None => match &path {
                    Some(path) if !path.join(".git").exists() => ProjectKind::Folder,
                    _ => ProjectKind::Code,
                },
            };
            let source = match (clone, path) {
                (Some(url), _) => Source::Clone(url),
                (None, Some(path)) => Source::Existing(path),
                (None, None) if kind == ProjectKind::Folder => Source::Empty,
                (None, None) => Source::Init,
            };
            let new = NewProject { name, kind, source, lead: None, trust_hooks };
            let quiet = global.json;
            let made = project::create_project(&here.company.path, &new, &mut |line| {
                if !quiet {
                    eprintln!("{line}");
                }
            })?;
            Ok(Out::new(
                format!("Created project {} ({}) in {}.", made.name, made.id, here.company.name),
                project_json(&made),
            ))
        },
        ProjectCommand::Rename { project, name } => {
            let made = project::set_name(&here.company.path, &project, &name)?;
            Ok(Out::new(format!("Project {} is now called {}.", made.id, made.name), project_json(&made)))
        },
        ProjectCommand::Hide { project } => {
            let made = project::set_hidden(&here.company.path, &project, true)?;
            Ok(Out::new(format!("{} is hidden from the sidebar.", made.name), project_json(&made)))
        },
        ProjectCommand::Unhide { project } => {
            let made = project::set_hidden(&here.company.path, &project, false)?;
            Ok(Out::new(format!("{} shows in the sidebar again.", made.name), project_json(&made)))
        },
        ProjectCommand::LandOnMain { project, off } => {
            crate::approval::refuse_agents(LANDING_IS_YOURS)?;
            let made = project::set_land_on_main(&here.company.path, &project, !off)?;
            let text = if made.land_on_main {
                format!("{}: approving a task now lands it on main and pushes main. No pull request.", made.name)
            } else {
                format!("{}: approving a task only marks it done. You merge it or open a pull request.", made.name)
            };
            Ok(Out::new(text, project_json(&made)))
        },
        ProjectCommand::Trust { project } => {
            crate::approval::refuse_agents(TRUST_IS_YOURS)?;
            let project = here.project(&project)?;
            let repo = project.repo().ok_or_else(|| format!("{} has no git repository.", project.name))?;
            let text = if loomfox_core::git::trusted(&repo) {
                format!("{} already runs its own hooks and filters.", repo.display())
            } else {
                let top = loomfox_core::git::trust(&repo)?;
                format!(
                    "Trusted {}. Its own hooks and filters now run when you start, commit or merge tasks; \
                     background reads still never run them.",
                    top.display()
                )
            };
            Ok(Out::new(text, project_json(&project)))
        },
        ProjectCommand::Remove { project, trash } => {
            let listed = here.project(&project)?;
            // Sessions record their folder as the system resolved it (/private/var for /var).
            let roots: Vec<PathBuf> = [Some(listed.path.clone()), listed.external.clone()]
                .into_iter()
                .flatten()
                .map(|dir| dir.real_path().unwrap_or(dir))
                .collect();
            let trash_dir = if trash { Some(project::trash_dir().ok_or("No Trash folder: set HOME.")?) } else { None };
            let removed = project::remove(&here.company.path, &project, trash_dir.as_deref())?;
            // Its agents' folders are gone from Loomfox: end them, as the app closes their tabs.
            let ended = crate::agent::end_sessions_under(&roots);
            let (text, value) = match removed {
                project::Removed::Dropped(made) => (
                    format!(
                        "Removed {} from Loomfox. Its files stay at {}, so you can add it again later.",
                        made.name,
                        made.external.as_deref().unwrap_or(&made.path).display()
                    ),
                    json!({ "id": made.id, "name": made.name, "trashed": Value::Null }),
                ),
                project::Removed::Trashed(made, to) => (
                    format!("Removed {} and moved its folder to the Trash.", made.name),
                    json!({ "id": made.id, "name": made.name, "trashed": to }),
                ),
            };
            Ok(Out::new(format!("{text}{}", ended_note(ended)), value))
        },
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let cwd = std::env::current_dir().map_err(|error| format!("No current folder: {error}"))?;
    Ok(cwd.join(path))
}

// Foxes.

/// A fox's `reports_to`, from its `fox.toml`.
/// Trusting a repository lets its own hooks, filters and Codex project settings run: the
/// user's decision, never an agent's.
const LANDING_IS_YOURS: &str = "Only you can choose how approved work lands: run `loomfox project land-on-main` in your own terminal, or use Loomfox.";
const TRUST_IS_YOURS: &str = "Only you can trust a project's repository: run `loomfox project trust` in your own terminal, or use Loomfox.";

/// The agent a worker's sessions start with when a launch names none: its own, else (with
/// `probe`, which reads the login shell's PATH) the default installed agent
/// ([`loomfox_agents::catalog::default_agent`]); empty when it has none and none is installed or
/// looked for. Lists don't probe, so a bot's `worker list` never waits on a login shell.
fn runs(here: &Here, fox: &loomfox_core::Fox, probe: bool) -> String {
    use loomfox_agents::catalog;
    if let Some(own) = Some(fox.agent.trim()).filter(|agent| !agent.is_empty()) {
        return own.to_string();
    }
    if !probe {
        return String::new();
    }
    let agents = here.agents();
    catalog::default_agent(&agents, &catalog::detect(&agents, &catalog::agent_path()), None).map(|spec| spec.id).unwrap_or_default()
}

/// A `--reports-to` value as stored: `you` and `user` (and the stored id itself, `GOD`, in any
/// case) mean the user; anything else is a bot id.
fn manager_id(to: &str) -> String {
    if [fox::GOD, "you", "user"].iter().any(|alias| to.trim().eq_ignore_ascii_case(alias)) { fox::GOD.to_string() } else { to.to_string() }
}

pub fn fox_json(here: &Here, fox: &loomfox_core::Fox) -> Value {
    let boss = fox.reports_to.trim().to_string();
    let foxes = here.foxes();
    let line = loomfox_core::org::lines(&foxes).remove(&fox.id).unwrap_or(loomfox_core::org::Line::Ok);
    json!({
        "id": fox.id,
        "name": fox.name,
        "role": fox.role,
        "reports_to": boss,
        "reports_to_name": match boss.as_str() {
            fox::GOD => "You".to_string(),
            "" => "nobody".to_string(),
            other => here.fox_name(other),
        },
        "reporting_line": if line.broken() { Value::from(line.label()) } else { Value::from("ok") },
        "pending": fox.pending,
        "paused_reason": fox.paused_reason,
        "budget": fox.budget.map(|budget| json!({
            "monthly_usd": budget.limit as f64 / 100.0,
            "spent_usd": budget.used as f64 / 100.0,
            "percent": budget.percent(),
            "soft_alert_pct": budget.soft_pct,
            "hard_stop": budget.on_limit != loomfox_core::usage::OnLimit::KeepGoing,
            "on_limit": budget.on_limit.key(),
        })),
        "permissions": {
            "may_propose_foxes": fox.may_propose_foxes,
            "may_publish_without_asking": fox.may_publish_without_asking,
        },
        "portrait": fox.portrait,
        "path": fox.path,
        // The agent its sessions start with when a launch names none.
        "runs": runs(here, fox, false),
    })
}

/// You (`GOD`: tasks with no fox) and every fox: what runs now (the most urgent live session,
/// its status and task), and how many tasks are in Doing and Review.
pub fn workers_json(here: &Here) -> Vec<Value> {
    let ids = here.fox_ids();
    let tasks: Vec<(String, Task)> = here
        .company
        .projects()
        .into_iter()
        .flat_map(|project| {
            task::list(&project, &ids, &|id| here.fox_name(id)).into_iter().map(move |task| (project.id.clone(), task))
        })
        .collect();
    let sessions = crate::agent::live_sessions();
    let rank = |status: &str| ["needs-you", "working", "running", "ready", "idle"].iter().position(|s| *s == status);
    let mut people = vec![(fox::GOD.to_string(), "You".to_string())];
    people.extend(here.foxes().into_iter().map(|fox| (fox.id, fox.name)));
    people
        .into_iter()
        .map(|(id, name)| {
            let mine = |fox: Option<&str>| if id == fox::GOD { fox.is_none() } else { fox == Some(id.as_str()) };
            let count = |status: TaskStatus| tasks.iter().filter(|(_, t)| mine(t.fox.as_deref()) && t.status == status).count();
            let now = sessions
                .iter()
                .filter(|session| mine(session["fox"].as_str()))
                .min_by_key(|session| rank(session["status"].as_str().unwrap_or_default()).unwrap_or(usize::MAX));
            let task = now.and_then(|session| {
                // The session file is in `projects/{id}/sessions/`.
                let project = Path::new(session["session_file"].as_str()?).parent()?.parent()?.file_name()?.to_str()?;
                let key = session["task"].as_str()?;
                tasks.iter().find(|(p, t)| p == project && t.key == key).map(|(p, t)| (p.clone(), t))
            });
            let status = match now {
                Some(session) => match session["status"].as_str().unwrap_or("working") {
                    "running" => "working",
                    other => other,
                },
                None => "idle",
            };
            json!({
                "id": id,
                "name": name,
                "status": status,
                "agent": now.map(|session| session["name"].clone()),
                "session": now.map(|session| session["session"].clone()),
                "current_task": task.map(|(project, task)| json!({"project": project, "task": task.key, "title": task.title})),
                "doing": count(TaskStatus::Doing),
                "review": count(TaskStatus::Review),
            })
        })
        .collect()
}

pub fn fox(global: &Global, command: FoxCommand) -> Result<Out> {
    let here = context::company(global)?;
    match command {
        FoxCommand::List => {
            let foxes = here.foxes();
            let workers = workers_json(&here);
            let worker = |id: &str| workers.iter().find(|worker| worker["id"] == id).cloned().unwrap_or_default();
            let mut text = format!(
                "{:<16} {:<20} {:<20} {:<10} {:>5} {:>6}  {}\n",
                "ID", "NAME", "ROLE", "STATUS", "DOING", "REVIEW", "CURRENT TASK"
            );
            let mut items = Vec::new();
            for fox in &foxes {
                let now = worker(&fox.id);
                let current = now["current_task"]["title"].as_str().unwrap_or("-");
                text.push_str(&format!(
                    "{:<16} {:<20} {:<20} {:<10} {:>5} {:>6}  {current}\n",
                    fox.id,
                    fox.name,
                    fox.role.clone().unwrap_or_default(),
                    now["status"].as_str().unwrap_or("idle"),
                    now["doing"].as_u64().unwrap_or(0),
                    now["review"].as_u64().unwrap_or(0),
                ));
                let mut item = fox_json(&here, fox);
                for key in ["status", "agent", "session", "current_task", "doing", "review"] {
                    item[key] = now[key].clone();
                }
                items.push(item);
            }
            if foxes.is_empty() {
                text = format!("No bots in {} yet.", here.company.name);
            }
            Ok(Out::new(text, Value::Array(items)))
        },
        FoxCommand::Show { fox } => {
            let fox = here.fox(&fox)?;
            let mut value = fox_json(&here, &fox);
            let runs = runs(&here, &fox, true);
            value["runs"] = runs.clone().into();
            let own = crate::skill::own_skills(&fox);
            value["skills"] = own.iter().map(|(name, source)| json!({ "name": name, "source": source })).collect();
            let mut text = format!("{} ({})\n", fox.name, fox.id);
            if let Some(role) = &fox.role {
                text.push_str(&format!("Role: {role}\n"));
            }
            text.push_str(&format!("Reports to: {}\n", value["reports_to_name"].as_str().unwrap_or_default()));
            match runs {
                agent if agent.is_empty() => text.push_str("Runs: no agent is installed\n"),
                agent => text.push_str(&format!("Runs: {agent} (start its tasks with --agent {agent})\n")),
            }
            if let Some(why) = loomfox_core::org::blocked(&here.foxes(), &fox.id) {
                text.push_str(&format!("Can't take tasks: {why}\n"));
            }
            if let Some(budget) = fox.budget {
                text.push_str(&format!(
                    "Budget: ${:.2} of ${:.2} this month ({}%)\n",
                    budget.used as f64 / 100.0,
                    budget.limit as f64 / 100.0,
                    budget.percent()
                ));
            }
            if fox.paused_reason.as_deref() == Some("budget") {
                text.push_str("Paused: it reached its monthly budget.\n");
            }
            if own.is_empty() {
                text.push_str("Skills of its own: none (it has the company's and the globe's)\n");
            } else {
                let listed: Vec<String> = own.iter().map(|(name, source)| format!("{name} ({source})")).collect();
                text.push_str(&format!("Skills of its own: {} (and the company's and the globe's)\n", listed.join(", ")));
            }
            text.push_str(&format!("Folder: {}\n", fox.path.display()));
            Ok(Out::new(text, value))
        },
        FoxCommand::Create { name, role, reports_to, portrait, why, skills, connectors, budget_usd, channel, trust_folders } => {
            if trust_folders {
                crate::approval::refuse_agents("Only you can let a bot's agent work in the company's folders.")?;
            }
            let others: Vec<String> = here.foxes().into_iter().map(|fox| fox.name).collect();
            let name = fox::validate_display_name(&name, &others)?;
            let reports_to = manager_id(&reports_to);
            if reports_to != fox::GOD {
                here.fox(&reports_to)?;
            }
            let portrait = match portrait.as_deref() {
                None => None,
                Some(spec) => Some(match spec.strip_prefix("sample:") {
                    Some(n) => {
                        let bytes = n
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| SAMPLES.get(n))
                            .ok_or("Sample portraits are sample:0 to sample:14.")?;
                        fox::Portrait::from_bytes(bytes.to_vec())?
                    },
                    None => fox::Portrait::from_file(&absolute(Path::new(spec))?)?,
                }),
            };
            let id = fox::unique_id(&fox::slug(&name), &here.fox_ids());
            // An agent asking for a fox files a hire for the user to approve; the fox waits.
            let session = crate::approval::agent_session();
            let new = fox::NewFox {
                id: id.clone(),
                name: name.clone(),
                role,
                reports_to,
                portrait,
                pending: session.is_some(),
                skills: here.skills_named(&skills)?,
                connectors,
                budget_usd,
                soul: fox::soul_starter(&name),
                ..Default::default()
            };
            if let Some(session) = session {
                return crate::approval::request_hire(&here, &session, new, why, budget_usd, channel);
            }
            fox::create_fox(&here.company.path, &new)?;
            // The bot is hired either way, and its grant is kept: the key is written again before
            // its first wake.
            if trust_folders
                && let Err(error) = loomfox_core::folder_trust::grant(&here.company.path, &id, &loomfox_core::folder_trust::user_claude_json().unwrap_or_default())
            {
                eprintln!("loomfox: {error}");
            }
            let made = here.fox(&id)?;
            Ok(Out::new(format!("Created bot {name} ({id})."), fox_json(&here, &made)))
        },
        FoxCommand::Set { fox, reports_to, monthly_usd } => {
            crate::approval::refuse_agents("Only you can change reporting lines and budgets.")?;
            let current = here.fox(&fox)?;
            if reports_to.is_none() && monthly_usd.is_none() {
                return Err("Give --reports-to or --monthly-usd.".into());
            }
            if let Some(to) = &reports_to {
                fox::set_reports_to(&here.company.path, &current.id, &manager_id(to))?;
            }
            if let Some(usd) = monthly_usd {
                fox::set_monthly_budget(&here.company.path, &current.id, usd)?;
            }
            let changed = here.fox(&current.id)?;
            Ok(Out::new(format!("Updated {}.", changed.name), fox_json(&here, &changed)))
        },
        FoxCommand::Skill { command } => match command {
            WorkerSkillCommand::Add { fox, names, copy, channel } => {
                let fox = here.fox(&fox)?;
                crate::skill::change(&here, crate::skill::Target::Bot(&fox), &names, true, copy, channel)
            },
            WorkerSkillCommand::Remove { fox, names, channel } => {
                let fox = here.fox(&fox)?;
                crate::skill::change(&here, crate::skill::Target::Bot(&fox), &names, false, false, channel)
            },
        },
        FoxCommand::Soul { fox, set } => {
            let current = here.fox(&fox)?;
            if let Some(file) = set {
                crate::approval::refuse_agents("Only you can change a bot's soul.")?;
                let file = absolute(&file)?;
                let text = std::fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
                loomfox_core::worker::set_soul(&here.company.path, &current.id, &text)?;
                let word = if text.trim().is_empty() { "Removed" } else { "Wrote" };
                return Ok(Out::new(
                    format!("{word} {}'s soul.", current.name),
                    json!({ "worker": current.id, "soul": text.trim() }),
                ));
            }
            let soul = loomfox_core::worker::settings(&here.company.path, &current.id).map(|s| s.soul).unwrap_or_default();
            let text = if soul.trim().is_empty() { format!("{} has no soul yet.", current.name) } else { soul.trim_end().to_string() };
            Ok(Out::new(text, json!({ "worker": current.id, "soul": soul.trim() })))
        },
        FoxCommand::Rename { fox, name } => {
            let current = here.fox(&fox)?;
            let others: Vec<String> =
                here.foxes().into_iter().filter(|other| other.id != current.id).map(|fox| fox.name).collect();
            let name = fox::validate_display_name(&name, &others)?;
            fox::set_name(&here.company.path, &current.id, &name)?;
            let renamed = here.fox(&current.id)?;
            Ok(Out::new(
                format!("{} is now called {name}; its id stays {}.", current.name, current.id),
                fox_json(&here, &renamed),
            ))
        },
    }
}

// Tasks.

pub fn task_json(here: &Here, task: &Task) -> Value {
    json!({
        "key": task.key,
        "id": task.id,
        "number": task.n,
        "goal": task.goal,
        "parent": task.parent,
        "deps": task.deps,
        "title": task.title,
        "status": task.status.as_str(),
        "fox": task.fox,
        "fox_name": task.fox.as_deref().map(|fox| here.fox_name(fox)),
        "worker": task.fox,
        "worker_name": task.fox.as_deref().map(|fox| here.fox_name(fox)),
        "agent": task.agent,
        "base": task.base,
        "branch": task.branch,
        "folder": task.dir,
        "started": task.started(),
        "created": task.created,
        "updated": task.updated,
        "merged_commit": task.merged_commit,
        "pr": task.pr,
        "legacy": task.legacy,
        "archived": task.archived,
        "blocked": task.blocked.as_ref().map(|blocked| json!({ "by": blocked.by, "reason": blocked.reason })),
        "body": task.body,
    })
}

fn task_table(here: &Here, tasks: &[Task]) -> String {
    if tasks.is_empty() {
        return "No tasks.\n".into();
    }
    let mut text = String::new();
    for task in tasks {
        let who = task.fox.as_deref().map(|fox| here.fox_name(fox)).unwrap_or_else(|| "you".into());
        let archived = if task.archived { "  (archived)" } else { "" };
        text.push_str(&format!("{:>4}  {:<8} {:<44} {who}{archived}\n", task.key, task.status.label(), clip(&task.title, 44)));
    }
    text
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(width - 1).collect();
    clipped.push('…');
    clipped
}

/// A task key as commands take it: a number, or `old-…` for work from before tasks.
fn check_key(key: &str) -> Result<()> {
    let short_id = key.split_once('-').is_some_and(|(prefix, n)| {
        !prefix.is_empty() && prefix.chars().all(|ch| ch.is_ascii_alphabetic()) && !n.is_empty() && n.chars().all(|ch| ch.is_ascii_digit())
    });
    let ok = key.chars().all(|ch| ch.is_ascii_digit()) && !key.is_empty()
        || short_id
        || key.strip_prefix("old-").is_some_and(|rest| !rest.is_empty() && !rest.contains(['/', '\\']) && rest != "..");
    if ok { Ok(()) } else { Err(format!("\"{key}\" isn't a task number or id.").into()) }
}

/// The project and task `key` names: in `project`, else in the one project that has it.
pub fn find_task(here: &Here, project: Option<&str>, key: &str) -> Result<(Project, Task)> {
    check_key(key)?;
    let ids = here.fox_ids();
    if let Some(project) = project {
        let project = here.project(project)?;
        let task = task::get(&project, &ids, key)?;
        return Ok((project, task));
    }
    let mut found: Vec<(Project, Task)> = here
        .company
        .projects()
        .into_iter()
        .filter_map(|project| task::get(&project, &ids, key).ok().map(|task| (project, task)))
        .collect();
    match found.len() {
        0 => Err(format!("No task {key} in {}.", here.company.name).into()),
        1 => Ok(found.remove(0)),
        _ => {
            let names: Vec<String> = found.iter().map(|(project, _)| project.id.clone()).collect();
            Err(format!("Task {key} is in several projects ({}); add --project.", names.join(", ")).into())
        },
    }
}

fn task_error(task: &Task, error: TaskError) -> Fail {
    match error {
        TaskError::Dirty(files) => format!(
            "Task {} has uncommitted changes: {}. Commit them, or run again with --commit-all (merge) or --force (discard, archive).",
            task.key,
            files.join(", ")
        )
        .into(),
        TaskError::Conflicts(files) => format!(
            "Merging task {} conflicts in: {}. Bring its base into the branch in {} and resolve them, then merge again.",
            task.key,
            files.join(", "),
            task.dir.display()
        )
        .into(),
        TaskError::Unmerged { branch, commits, dirty } => {
            let dirty = if dirty.is_empty() { String::new() } else { format!(", and uncommitted changes in {}", dirty.join(", ")) };
            let s = if commits == 1 { "" } else { "s" };
            format!(
                "Task {}'s branch {branch} has {commits} commit{s} its base doesn't{dirty}. Run again with --force to throw them away (git branch -D), or archive it to keep the branch.",
                task.key
            )
            .into()
        },
        TaskError::Moved(message) | TaskError::Message(message) => message.into(),
    }
}

fn ended_note(ended: usize) -> String {
    match ended {
        0 => String::new(),
        1 => " Its session was ended.".into(),
        n => format!(" Its {n} sessions were ended."),
    }
}

fn body_text(body: Option<String>, file: Option<PathBuf>) -> Result<String> {
    if let Some(body) = body {
        return Ok(body);
    }
    match file {
        None => Ok(String::new()),
        Some(path) if path.as_os_str() == "-" => {
            let mut text = String::new();
            std::io::stdin().take(1 << 20).read_to_string(&mut text).map_err(|error| format!("stdin: {error}"))?;
            Ok(text)
        },
        Some(path) => {
            std::fs::read_to_string(&path).map_err(|error| format!("Could not read {}: {error}", path.display()).into())
        },
    }
}

fn task_line(here: &Here, project: &Project, task: &Task) -> String {
    let mut text = format!("Task {}: {} · {}\n", task.key, task.title, task.status.label());
    if let Some(fox) = &task.fox {
        text.push_str(&format!("Bot: {}\n", here.fox_name(fox)));
    }
    if let Some(agent) = &task.agent {
        text.push_str(&format!("Agent: {agent}\n"));
    }
    if let Some(branch) = &task.branch {
        match project.repo().and_then(|repo| task::base_branch(&repo, task)) {
            Some(base) => text.push_str(&format!("Branch: {branch} (from {base})\n")),
            None => text.push_str(&format!("Branch: {branch}\n")),
        }
    }
    if task.started() {
        text.push_str(&format!("Folder: {}\n", task.dir.display()));
    }
    if let Some(commit) = &task.merged_commit {
        text.push_str(&format!("Merged: {commit}\n"));
    }
    if !task.body.trim().is_empty() {
        text.push_str(&format!("\n{}\n", task.body.trim()));
    }
    text
}

pub fn task(global: &Global, command: TaskCommand) -> Result<Out> {
    let here = context::company(global)?;
    let ids = here.fox_ids();
    match command {
        TaskCommand::List { project, status, fox, archived } => {
            let projects = match project {
                Some(project) => vec![here.project(&project)?],
                None => here.company.projects(),
            };
            if let Some(fox) = &fox {
                here.fox(fox)?;
            }
            let mut text = String::new();
            let mut items = Vec::new();
            for project in projects {
                let tasks: Vec<Task> = task::list(&project, &ids, &|id| here.fox_name(id))
                    .into_iter()
                    .filter(|task| match status {
                        Some(status) => task.status == status_of(status),
                        None => task.status != TaskStatus::Discarded,
                    })
                    .filter(|task| fox.is_none() || task.fox == fox)
                    .filter(|task| archived || !task.archived)
                    .collect();
                if tasks.is_empty() {
                    continue;
                }
                text.push_str(&format!("{}\n{}\n", project.name, task_table(&here, &tasks)));
                for task in &tasks {
                    let mut item = task_json(&here, task);
                    item["project"] = project.id.clone().into();
                    items.push(item);
                }
            }
            if items.is_empty() {
                text = "No tasks.".into();
            }
            Ok(Out::new(text, Value::Array(items)))
        },
        TaskCommand::Show { task, project } => {
            let (project, task) = find_task(&here, project.as_deref(), &task)?;
            let mut value = task_json(&here, &task);
            let text = task_line(&here, &project, &task);
            value["project"] = project.id.into();
            Ok(Out::new(text, value))
        },
        TaskCommand::Create { project, title, body, body_file, fox, agent, start, deps, goal, parent } => {
            if agent.is_some() && !start {
                return Err("--agent needs --start (or use task start).".into());
            }
            let project = here.project(&project)?;
            if let Some(fox) = &fox {
                here.assignable(fox)?;
            }
            if let Some(agent) = &agent
                && !here.agents().iter().any(|spec| &spec.id == agent)
            {
                return Err(format!("No agent \"{agent}\"; see `loomfox agent installed`.").into());
            }
            if let Some(goal) = goal
                && !loomfox_core::goal::list(&here.company.path).iter().any(|item| item.n == goal)
            {
                return Err(format!("There is no goal {goal}; see `loomfox goal list`.").into());
            }
            // Dependencies and the parent are kept as short ids (KTS-3), whatever was typed.
            let id_of = |key: &str| -> Result<String> {
                let (_, found) = find_task(&here, None, key.trim())?;
                Ok(found.id.clone().unwrap_or(found.key.clone()))
            };
            let deps = deps.iter().filter(|dep| !dep.trim().is_empty()).map(|dep| id_of(dep)).collect::<Result<Vec<_>>>()?;
            let parent = parent.as_deref().map(id_of).transpose()?;
            let new = NewTask {
                title: title.trim().to_string(),
                body: body_text(body, body_file)?.trim().to_string(),
                fox,
                agent,
                goal,
                parent,
                deps,
                ..NewTask::default()
            };
            if new.title.is_empty() {
                return Err("Give the task a title.".into());
            }
            let made = task::create(&project, &new)?;
            // --start --agent: the same as `task start --agent`, a session on it now.
            if let Some(agent) = new.agent.clone() {
                let launched = crate::agent::launch_agent(&here, Some(made.key.clone()), &project.id, Some(agent), None, None)?;
                return Ok(Out::new(format!("Created task {} in {}: {}.\n{}", made.key, project.id, made.title, launched.text), launched.json));
            }
            let made = if start { task::start(&project, &made)? } else { made };
            let mut value = task_json(&here, &made);
            value["project"] = project.id.clone().into();
            let started = if start { format!(", started in {}", made.dir.display()) } else { String::new() };
            Ok(Out::new(format!("Created task {} in {}: {}{started}.", made.key, project.id, made.title), value))
        },
        TaskCommand::Start { task, project, agent: Some(agent), prompt, anyway } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // Refused while tasks it waits for aren't done, unless you said to start anyway.
            if anyway && item.status == TaskStatus::Todo {
                task::start_anyway(&project, &item)?;
            }
            crate::agent::launch_agent(&here, Some(item.key.clone()), &project.id, Some(agent), None, prompt)
        },
        TaskCommand::Ready { project } => {
            let projects = match &project {
                Some(id) => vec![here.project(id)?],
                None => here.company.projects(),
            };
            let ids = here.fox_ids();
            let all: Vec<(String, Task)> = here
                .company
                .projects()
                .into_iter()
                .flat_map(|project| task::list(&project, &ids, &|id: &str| id.to_string()).into_iter().map(move |task| (project.id.clone(), task)))
                .collect();
            let done = |dep: &str| {
                all.iter().any(|(_, task)| {
                    (task.id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(dep)) || task.key == dep) && task.status == TaskStatus::Done
                })
            };
            let wanted: Vec<String> = projects.iter().map(|project| project.id.clone()).collect();
            let ready: Vec<&(String, Task)> = all
                .iter()
                .filter(|(project, task)| wanted.contains(project) && task.status == TaskStatus::Todo && !task.legacy)
                .filter(|(_, task)| task.deps.iter().all(|dep| done(dep)))
                .collect();
            let lines: Vec<String> = ready
                .iter()
                .map(|(project, task)| format!("{:<8} {project}  {}", task.id.clone().unwrap_or(task.key.clone()), task.title))
                .collect();
            let text = if lines.is_empty() { "No task is ready to start.".to_string() } else { lines.join("\n") };
            Ok(Out::new(
                text,
                json!({ "tasks": ready.iter().map(|(project, task)| { let mut value = task_json(&here, task); value["project"] = project.clone().into(); value }).collect::<Vec<_>>() }),
            ))
        },
        TaskCommand::Start { task, project, agent: None, prompt: _, anyway } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let started = if anyway { task::start_anyway(&project, &item)? } else { task::start(&project, &item)? };
            Ok(Out::new(
                format!(
                    "Started task {} on {} in {}.",
                    started.key,
                    started.branch.as_deref().unwrap_or("its folder"),
                    started.dir.display()
                ),
                task_json(&here, &started),
            ))
        },
        TaskCommand::Move { task, status, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let status = status_of(status);
            if matches!(status, TaskStatus::Done | TaskStatus::Discarded) {
                return Err("Done comes from `task merge`, and Discarded from `task discard`.".into());
            }
            let moved = task::set_status(&project, &item, status)?;
            Ok(Out::new(format!("Task {} is now {}.", moved.key, moved.status.label()), task_json(&here, &moved)))
        },
        TaskCommand::Assign { task, fox, you, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // `--worker none` from before `--you` still means you.
            let fox = if you { None } else { fox.filter(|fox| fox != "none") };
            if let Some(fox) = &fox {
                here.assignable(fox)?;
            }
            let assigned = task::assign(&project, &item, fox.as_deref())?;
            let who = assigned.fox.as_deref().map(|fox| here.fox_name(fox)).unwrap_or_else(|| "you".into());
            Ok(Out::new(format!("Task {} is assigned to {who}.", assigned.key), task_json(&here, &assigned)))
        },
        TaskCommand::Block { task, by, reason, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let by = by.trim().to_string();
            if by.is_empty() {
                return Err("Say what it waits on with --by: you, a bot's id or a task's id.".into());
            }
            let blocked = task::set_blocked(&project, &item, Some(task::Blocked { by: by.clone(), reason }))?;
            let who = if by == "you" { "you".to_string() } else { here.fox_name(&by) };
            Ok(Out::new(format!("Task {} is blocked on {who}.", blocked.key), task_json(&here, &blocked)))
        },
        TaskCommand::Parent { task, to, none, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let parent = match (to, none) {
                (Some(to), false) => {
                    let (_, found) = find_task(&here, None, to.trim())?;
                    Some(found.id.clone().unwrap_or(found.key.clone()))
                },
                _ => None,
            };
            let linked = task::set_parent(&project, &item, parent.as_deref())?;
            let text = match &linked.parent {
                Some(parent) => format!("Task {} is now a sub-task of {parent}.", linked.key),
                None => format!("Task {} is no longer a sub-task.", linked.key),
            };
            Ok(Out::new(text, task_json(&here, &linked)))
        },
        TaskCommand::Order { task, subtasks, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let order = subtasks
                .iter()
                .filter(|key| !key.trim().is_empty())
                .map(|key| find_task(&here, None, key.trim()).map(|(_, found)| found.id.clone().unwrap_or(found.key.clone())))
                .collect::<Result<Vec<_>>>()?;
            let ordered = task::set_subtask_order(&project, &item, &order)?;
            let order = task::subtask_order(&ordered);
            Ok(Out::new(format!("Task {}'s sub-tasks go {}.", ordered.key, order.join(", ")), json!({ "task": ordered.id, "subtasks": order })))
        },
        TaskCommand::Unblock { task, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let cleared = task::set_blocked(&project, &item, None)?;
            Ok(Out::new(format!("Task {} is no longer blocked.", cleared.key), task_json(&here, &cleared)))
        },
        TaskCommand::Say { task, text, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // A session running as a bot says it as that bot; anyone else, as you.
            let by = std::env::var("LOOMFOX_FOX")
                .ok()
                .filter(|id| here.company.foxes().iter().any(|each| each.id == *id))
                .unwrap_or_else(|| fox::GOD.to_string());
            let said = task::post(&project, &item, &by, &text)?;
            let id = item.id.clone().unwrap_or_else(|| item.key.clone());
            let who = if by == fox::GOD { "you".to_string() } else { here.fox_name(&by) };
            Ok(Out::new(
                format!("Said in task {id}'s chat, as {who}."),
                json!({ "task": id, "project": project.id, "by": said.by, "ts": said.ts, "text": said.text }),
            ))
        },
        TaskCommand::Edit { task, project, title, body, body_file, append } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // A session running as a bot edits as that bot; anyone else, as you.
            let by = std::env::var("LOOMFOX_FOX")
                .ok()
                .filter(|id| here.company.foxes().iter().any(|each| each.id == *id))
                .unwrap_or_else(|| fox::GOD.to_string());
            let body = if body.is_some() || body_file.is_some() { Some(body_text(body, body_file)?) } else { None };
            let edited = task::edit(&project, &item, title.as_deref(), body.as_deref(), append.as_deref(), &by)?;
            let id = edited.id.clone().unwrap_or_else(|| edited.key.clone());
            let text = if edited == item { format!("Task {id} already reads that way.") } else { format!("Edited task {id}.") };
            let mut value = task_json(&here, &edited);
            value["project"] = project.id.into();
            Ok(Out::new(text, value))
        },
        TaskCommand::Diff { task, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let files = task::diff(&project, &item)?;
            let text: String = files.iter().map(|file| file.text.clone()).collect();
            let value = json!({
                "task": item.key,
                "base": item.base,
                "branch": item.branch,
                "files": files.iter().map(|file| json!({ "path": file.path, "diff": file.text })).collect::<Vec<_>>(),
            });
            Ok(Out::new(if files.is_empty() { "No changes yet.".into() } else { text }, value))
        },
        TaskCommand::Merge { task, commit_all, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // Sessions record their folder as the system resolved it (/private/var for /var).
            let dir = item.dir.real_path().unwrap_or_else(|_| item.dir.clone());
            // The base the merge lands in, read before it: the folder and branch are gone after.
            let into = project.repo().and_then(|repo| task::base_branch(&repo, &item)).map(|base| task::merge_target(&base).to_string());
            let merged = task::merge(&project, &item, commit_all).map_err(|error| task_error(&item, error))?;
            let ended = crate::agent::end_sessions_in(&dir);
            Ok(Out::new(
                format!(
                    "Merged task {}{} ({}); its folder and branch are gone.{}",
                    merged.key,
                    into.map(|base| format!(" into {base}")).unwrap_or_default(),
                    merged.merged_commit.as_deref().map(|sha| &sha[..sha.len().min(7)]).unwrap_or(""),
                    ended_note(ended)
                ),
                task_json(&here, &merged),
            ))
        },
        TaskCommand::Pr { task, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let pr_json = |pr: &loomfox_core::pr::Pr| {
                json!({
                    "number": pr.number,
                    "url": pr.url,
                    "state": pr.state.label(),
                    "checks": { "passed": pr.checks.passed, "failed": pr.checks.failed, "pending": pr.checks.pending },
                    "merge_commit": pr.merge_commit,
                })
            };
            if item.pr.is_none() {
                let (item, pr) = loomfox_core::pr::open(&project, &item)?;
                let mut value = task_json(&here, &item);
                value["pull_request"] = pr_json(&pr);
                return Ok(Out::new(format!("Opened pull request #{} for task {}: {}", pr.number, item.key, pr.url), value));
            }
            let was = item.status;
            let (item, pr) = loomfox_core::pr::sync(&project, &item)?;
            let pr = pr.ok_or("The task has no pull request.")?;
            let mut value = task_json(&here, &item);
            value["pull_request"] = pr_json(&pr);
            let done = if was != item.status { format!("\nIt merged on GitHub: task {} is Done.", item.key) } else { String::new() };
            Ok(Out::new(format!("Task {}: {}\n{}{done}", item.key, pr.summary(), pr.url), value))
        },
        TaskCommand::Archive { task, force, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let dir = item.dir.real_path().unwrap_or_else(|_| item.dir.clone());
            let put = task::archive(&project, &item, force).map_err(|error| task_error(&item, error))?;
            let ended = crate::agent::end_sessions_in(&dir);
            let kept = put.branch.as_deref().map(|branch| format!(" Its branch {branch} is kept.")).unwrap_or_default();
            Ok(Out::new(format!("Archived task {}: {}.{kept}{}", put.key, put.title, ended_note(ended)), task_json(&here, &put)))
        },
        TaskCommand::Unarchive { task, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            let back = task::unarchive(&project, &item)?;
            let folder = if back.started() { format!(", in {}", back.dir.display()) } else { String::new() };
            Ok(Out::new(format!("Unarchived task {}: {}{folder}.", back.key, back.title), task_json(&here, &back)))
        },
        TaskCommand::Delete { task, keep_subtasks, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // What runs is the host's to say; a host that doesn't answer can't say nothing does.
            let running = crate::agent::running_session_files().ok_or("Couldn’t check for running sessions: the session host didn’t answer. Nothing was deleted.")?;
            let trash = loomfox_core::project::trash_dir().ok_or("No Trash folder: set HOME.")?;
            let options = loomfox_core::task_delete::Options { keep_subtasks, running };
            let gone = loomfox_core::task_delete::delete(&here.company, &project, &item.key, &options, &trash)?;
            let label = gone.task.label();
            let mut text = format!("Deleted task {label}: {}. It is in the Trash: {}.", gone.task.title, gone.moved_to.display());
            if let Some(kept) = gone.kept_branch() {
                text.push_str(&format!(" Its branch is kept as {kept}."));
            }
            let under = gone.gone.len() - 1;
            if under > 0 {
                text.push_str(&format!(" {under} sub-task{} went with it.", if under == 1 { "" } else { "s" }));
            }
            let stopped = gone.changes.iter().filter(|change| matches!(change, loomfox_core::task_delete::Change::Deps { .. } | loomfox_core::task_delete::Change::Blocked { .. })).count();
            if stopped > 0 {
                text.push_str(&format!(" {stopped} task{} stopped waiting for it.", if stopped == 1 { "" } else { "s" }));
            }
            for missed in &gone.missed {
                text.push_str(&format!(" {missed}"));
            }
            let value = json!({
                "deleted": gone.gone.iter().map(|one| json!({ "project": one.task.project, "key": one.task.key, "id": one.task.id, "title": one.task.title })).collect::<Vec<_>>(),
                "trash": gone.moved_to,
                "kept_branch": gone.kept_branch(),
            });
            Ok(Out::new(text, value))
        },
        TaskCommand::Discard { task, force, project } => {
            let (project, item) = find_task(&here, project.as_deref(), &task)?;
            // Sessions record their folder as the system resolved it (/private/var for /var).
            let dir = item.dir.real_path().unwrap_or_else(|_| item.dir.clone());
            let gone = task::discard(&project, &item, force).map_err(|error| task_error(&item, error))?;
            let ended = crate::agent::end_sessions_in(&dir);
            Ok(Out::new(
                format!("Discarded task {}: {}.{}", gone.key, gone.title, ended_note(ended)),
                task_json(&here, &gone),
            ))
        },
    }
}

/// A repository's name from its URL: "https://github.com/acme/site.git" → "site".
fn repo_name(url: &str) -> Option<String> {
    let last = url.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty()).then(|| name.to_string())
}
