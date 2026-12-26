//! Where commands work: the Loomfox folder, the company, its projects and foxes; and the
//! commands about Loomfox itself (status, open, skills).

use loomfox_core::platform::RealPath;
use std::path::{Path, PathBuf};

use loomfox_agents::catalog::{self, AgentSpec};
use loomfox_core::agent_skill;
use loomfox_core::agents::AgentsFile;
use loomfox_core::{Company, Fox, Loomfox, Project};
use serde_json::json;

use crate::cli::{SetupCommand, SkillsCommand};
use crate::{Fail, Out, Result};

/// Options every command takes.
pub struct Global {
    pub company: Option<String>,
    pub json: bool,
}

/// `LOOMFOX_ROOT`, else `~/loomfox`.
pub fn root() -> Result<PathBuf> {
    std::env::var_os("LOOMFOX_ROOT")
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
        .or_else(Loomfox::default_root)
        .ok_or_else(|| Fail::from("No Loomfox folder: set LOOMFOX_ROOT or HOME."))
}

/// A company and the globe it's in.
pub struct Here {
    pub company: Company,
    pub globe: PathBuf,
}

impl Here {
    pub fn foxes(&self) -> Vec<Fox> {
        self.company.foxes()
    }

    pub fn fox_ids(&self) -> Vec<String> {
        self.foxes().into_iter().map(|fox| fox.id).collect()
    }

    /// A fox's shown name ([`loomfox_core::fox::shown_name`]): never an unknown id as if it were a name.
    pub fn fox_name(&self, id: &str) -> String {
        loomfox_core::fox::shown_name(&self.company.path, id)
    }

    /// The fox with id `id` (exactly; ids are what commands take).
    pub fn fox(&self, id: &str) -> Result<Fox> {
        if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
            return Err(format!("\"{id}\" isn't a bot id.").into());
        }
        self.foxes().into_iter().find(|fox| fox.id == id).ok_or_else(|| {
            Fail::from(format!("No bot \"{id}\" in {}. Bots: {}.", self.company.name, self.fox_ids().join(", ")))
        })
    }

    /// The fox `id`, if it can be given tasks: not a hire waiting for approval, and with a whole
    /// reporting line (see `loomfox_core::org`).
    pub fn assignable(&self, id: &str) -> Result<Fox> {
        let fox = self.fox(id)?;
        match loomfox_core::org::blocked(&self.foxes(), id) {
            Some(why) => Err(why.into()),
            None => Ok(fox),
        }
    }

    /// The company's and its globe's skills called `names`, for a new fox to copy.
    pub fn skills_named(&self, names: &[String]) -> Result<Vec<loomfox_core::SkillEntry>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let globe = loomfox_core::Globe {
            account: self.globe.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default(),
            path: self.globe.clone(),
        };
        let all = loomfox_core::Scope::new(&globe, Some(&self.company), None).skills();
        names
            .iter()
            .map(|name| {
                all.iter().find(|skill| &skill.name == name).cloned().ok_or_else(|| {
                    let known: Vec<String> = all.iter().map(|skill| skill.name.clone()).collect();
                    Fail::from(format!("No skill \"{name}\". Skills: {}.", known.join(", ")))
                })
            })
            .collect()
    }

    /// The project with id `id`.
    pub fn project(&self, id: &str) -> Result<Project> {
        let dir = loomfox_core::project::project_dir(&self.company.path, id)?;
        if !dir.is_dir() || Project::open(&dir).removed {
            let ids: Vec<String> = self.company.projects().into_iter().map(|project| project.id).collect();
            return Err(format!("No project \"{id}\" in {}. Projects: {}.", self.company.name, ids.join(", ")).into());
        }
        Ok(Project::open(dir))
    }

    /// The agents of the company's globe: the built-ins with `agents.toml` applied, then its
    /// custom agents.
    pub fn agents(&self) -> Vec<AgentSpec> {
        let file = AgentsFile::load(&AgentsFile::path(&self.globe)).unwrap_or_default();
        catalog::agents(&file)
    }
}

/// Every company in every globe, with its globe; only one globe's when `LOOMFOX_GLOBE` names it.
pub fn companies(root: &Path) -> Vec<Here> {
    companies_in(root, std::env::var("LOOMFOX_GLOBE").ok().as_deref().filter(|globe| !globe.is_empty()))
}

/// The companies of the globe `wanted` names (folder or name, ignoring case), or of every globe.
fn companies_in(root: &Path, wanted: Option<&str>) -> Vec<Here> {
    let Ok(loomfox) = Loomfox::open(root) else { return Vec::new() };
    loomfox
        .globes()
        .into_iter()
        .filter(|globe| {
            wanted.is_none_or(|wanted| {
                globe.path.file_name().is_some_and(|folder| folder.to_string_lossy().eq_ignore_ascii_case(wanted))
                    || globe.name().eq_ignore_ascii_case(wanted)
            })
        })
        .flat_map(|globe| globe.companies().into_iter().map(move |company| Here { company, globe: globe.path.clone() }))
        .collect()
}

/// The file naming the company `--company` last chose.
fn last_used(root: &Path) -> PathBuf {
    root.join(".loomfox-cli-company")
}

/// The company `wanted` names (id or name, ignoring case); else the only one; else the run's
/// (`LOOMFOX_COMPANY`); else the one used last. Naming one remembers it.
pub fn company(global: &Global) -> Result<Here> {
    let here = company_named(global.company.as_deref())?;
    // Older versions made an empty "discovery" project in every company: gone if untouched.
    if let Some(trash) = loomfox_core::project::trash_dir() {
        let _ = loomfox_core::project::retire_discovery(&here.company.path, &trash);
    }
    Ok(here)
}

pub fn company_named(wanted: Option<&str>) -> Result<Here> {
    let root = root()?;
    let mut all = companies(&root);
    if all.is_empty() {
        return Err(format!("No companies in {}.", root.display()).into());
    }
    let listing = |all: &[Here]| all.iter().map(|here| here.company.id.clone()).collect::<Vec<_>>().join(", ");
    if let Some(wanted) = wanted {
        let lower = wanted.to_lowercase();
        let Some(ix) =
            all.iter().position(|here| here.company.id == wanted || here.company.name.to_lowercase() == lower)
        else {
            return Err(format!("No company \"{wanted}\". Companies: {}.", listing(&all)).into());
        };
        let here = all.swap_remove(ix);
        let _ = std::fs::write(last_used(&root), here.company.path.to_string_lossy().as_bytes());
        return Ok(here);
    }
    if all.len() == 1 {
        return Ok(all.remove(0));
    }
    // A run Loomfox started works in its company (LOOMFOX_COMPANY), without changing the last used.
    if let Some(named) = std::env::var("LOOMFOX_COMPANY").ok().filter(|named| !named.is_empty()) {
        let lower = named.to_lowercase();
        if let Some(ix) = all.iter().position(|here| here.company.id == named || here.company.name.to_lowercase() == lower) {
            return Ok(all.swap_remove(ix));
        }
    }
    let last = std::fs::read_to_string(last_used(&root)).ok().map(|text| PathBuf::from(text.trim()));
    if let Some(ix) = all.iter().position(|here| Some(&here.company.path) == last.as_ref()) {
        return Ok(all.swap_remove(ix));
    }
    Err(format!("Several companies; choose one with --company: {}.", listing(&all)).into())
}

pub fn status(global: &Global) -> Result<Out> {
    let root = root()?;
    let all = companies(&root);
    let current = company(global).ok();
    let host_dir = loomfox_host::dir();
    let sessions = host_dir.as_deref().and_then(|dir| loomfox_host::client::Host::connect(dir).ok()).map(|host| {
        let list = host.list().unwrap_or_default();
        host.close();
        list
    });
    let running = sessions.as_ref().map(|list| list.iter().filter(|info| info.exited.is_none()).count());
    let mut text = format!("Loomfox {}\nLoomfox folder: {}\n", env!("CARGO_PKG_VERSION"), root.display());
    text.push_str(&format!("Companies: {}\n", all.len()));
    match &current {
        Some(here) => text.push_str(&format!("Company: {} ({})\n", here.company.name, here.company.id)),
        None if all.len() > 1 => text.push_str("Company: none chosen (use --company)\n"),
        None => {},
    }
    match running {
        Some(running) => text.push_str(&format!("Session host: running, {running} sessions running\n")),
        None => text.push_str("Session host: not running (agent launch starts it)\n"),
    }
    Ok(Out::new(
        text,
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "root": root,
            "companies": all.len(),
            "company": current.as_ref().map(|here| json!({ "id": here.company.id, "name": here.company.name })),
            "host": { "dir": host_dir, "running": running.is_some(), "sessions": running },
        }),
    ))
}

/// The Loomfox app: the bundle this CLI is inside, else the installed one.
pub fn open(dry_run: bool) -> Result<Out> {
    // Through ~/.local/bin/loomfox, a link into the bundle: follow it.
    let exe = std::env::current_exe().ok().map(|exe| exe.real_path().unwrap_or(exe));
    let bundle = exe
        .as_deref()
        .and_then(|exe| exe.ancestors().find(|dir| dir.extension().is_some_and(|ext| ext == "app")))
        .map(Path::to_path_buf);
    let args: Vec<String> = match &bundle {
        Some(bundle) => vec![bundle.to_string_lossy().to_string()],
        None => vec!["-b".into(), "si.loomfox.app".into()],
    };
    let shown = format!("open {}", args.join(" "));
    if dry_run {
        let command: Vec<String> = std::iter::once("open".to_string()).chain(args).collect();
        return Ok(Out::new(shown, json!({ "command": command, "opened": false })));
    }
    let status = loomfox_core::platform::command("/usr/bin/open")
        .args(&args)
        .status()
        .map_err(|error| Fail::from(format!("Could not run open: {error}")))?;
    if !status.success() {
        return Err("Could not open Loomfox. Is it installed in /Applications?".into());
    }
    Ok(Out::new("Opened Loomfox.", json!({ "opened": true })))
}

/// The home folder skills go under: `LOOMFOX_SKILLS_HOME` (tests) or `HOME`.
fn skills_home() -> Result<PathBuf> {
    loomfox_core::skills::home().filter(|home| !home.as_os_str().is_empty()).ok_or_else(|| "No HOME.".into())
}

/// The login shell's PATH, with the stub agents of tests and screenshots first.
fn agent_path() -> String {
    catalog::agent_path()
}

fn skill_json(home: &Path, target: agent_skill::Target) -> serde_json::Value {
    let state = agent_skill::state(home, target);
    let word = match &state {
        agent_skill::State::Missing => "missing",
        agent_skill::State::Current => "current",
        agent_skill::State::Outdated(_) => "outdated",
        agent_skill::State::New(_) => "new",
        agent_skill::State::Edited => "edited",
        agent_skill::State::Linked => "linked",
    };
    let skills: Vec<_> = agent_skill::SKILLS
        .into_iter()
        .map(|skill| {
            json!({ "skill": skill.name, "path": target.file_of(home, skill), "detail": agent_skill::skill_state(home, target, skill).label() })
        })
        .collect();
    json!({ "agent": target.id, "name": target.name, "path": target.file(home), "state": word, "detail": state.label(), "skills": skills })
}

pub fn skills(command: SkillsCommand) -> Result<Out> {
    let home = skills_home()?;
    match command {
        SkillsCommand::Install { agent, force } => {
            let targets: Vec<agent_skill::Target> = match agent.as_deref() {
                Some("all") => agent_skill::TARGETS.to_vec(),
                Some(id) => vec![agent_skill::Target::by_agent(id).ok_or_else(|| {
                    let ids: Vec<&str> = agent_skill::TARGETS.iter().map(|target| target.id).collect();
                    Fail::from(format!("No skill folder for \"{id}\": use {} or all.", ids.join(", ")))
                })?],
                None => {
                    let specs = catalog::builtins();
                    let found = catalog::detect(&specs, &agent_path());
                    agent_skill::applicable(&home, |agent| {
                        specs
                            .iter()
                            .any(|spec| spec.id == agent && found.get(&spec.command).is_some_and(Option::is_some))
                    })
                },
            };
            let mut text = String::new();
            let mut items = Vec::new();
            let mut failed = Vec::new();
            for target in targets {
                match agent_skill::install(&home, target, force) {
                    Ok(_) => {
                        let files: Vec<String> =
                            agent_skill::SKILLS.into_iter().map(|skill| target.file_of(&home, skill).display().to_string()).collect();
                        text.push_str(&format!("{}: {} ({})\n", target.name, files.join(", "), agent_skill::version()))
                    },
                    Err(error) => failed.push(format!("{}: {error}", target.name)),
                }
                items.push(skill_json(&home, target));
            }
            if !failed.is_empty() {
                return Err(failed.join("\n").into());
            }
            Ok(Out::new(text, json!(items)))
        },
        SkillsCommand::Status => {
            let items: Vec<_> = agent_skill::TARGETS.into_iter().map(|target| skill_json(&home, target)).collect();
            let mut text = format!("Loomfox skills {}\n", agent_skill::version());
            for item in &items {
                text.push_str(&format!(
                    "{:<24} {:<40} {}\n",
                    item["name"].as_str().unwrap_or_default(),
                    item["detail"].as_str().unwrap_or_default(),
                    item["path"].as_str().unwrap_or_default()
                ));
            }
            Ok(Out::new(text, json!({ "version": agent_skill::version(), "agents": items })))
        },
    }
}

pub fn setup(command: SetupCommand) -> Result<Out> {
    use loomfox_core::setup;
    let home = loomfox_core::platform::home().filter(|home| !home.is_empty()).map(PathBuf::from).ok_or("No HOME.")?;
    let bin = setup::bin_dir(&home);
    let this = || std::env::current_exe().map(|exe| exe.real_path().unwrap_or(exe)).map_err(|e| e.to_string());
    match command {
        SetupCommand::Cli { target } => {
            let target = match target {
                Some(target) => target,
                None => this()?,
            };
            let link = setup::link_cli(&bin, &target)?;
            Ok(Out::new(
                format!("Linked {} → {}", link.display(), target.display()),
                json!({ "link": link, "target": target }),
            ))
        },
        SetupCommand::Status => {
            let target = this()?;
            let link = match setup::cli_link(&bin, &target) {
                setup::CliLink::Missing => "missing".to_string(),
                setup::CliLink::Linked => "linked".to_string(),
                setup::CliLink::Stale(to) => format!("stale (→ {})", to.display()),
                setup::CliLink::Blocked => "a file that isn't Loomfox's".to_string(),
            };
            let shell = setup::login_shell();
            let path = setup::login_path(&shell, setup::SHELL_TIMEOUT);
            let on_path = path.as_deref().map(|path| setup::path_has(path, &bin));
            let skills_home = skills_home()?;
            let skills: Vec<_> =
                agent_skill::TARGETS.into_iter().map(|target| skill_json(&skills_home, target)).collect();
            let mut text = format!("Command: {}/loomfox: {link}\n", bin.display());
            text.push_str(&match on_path {
                Some(true) => format!("PATH: {} is on {shell}'s PATH\n", bin.display()),
                Some(false) => format!("PATH: {} is not on {shell}'s PATH\n", bin.display()),
                None => format!("PATH: {shell} didn't answer\n"),
            });
            for skill in &skills {
                text.push_str(&format!(
                    "Skill for {}: {}\n",
                    skill["name"].as_str().unwrap_or_default(),
                    skill["detail"].as_str().unwrap_or_default()
                ));
            }
            Ok(Out::new(
                text,
                json!({ "bin": bin, "link": link, "shell": shell, "on_path": on_path, "skills": skills }),
            ))
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_named_globe_keeps_only_its_companies() {
        let dir = tempfile::tempdir().unwrap();
        for (globe, company) in [("client-work", "acme"), ("personal", "kitsune")] {
            let path = dir.path().join("globes").join(globe).join("companies").join(company);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("company.toml"), format!("name = \"{company}\"\n")).unwrap();
        }
        std::fs::write(dir.path().join("globes/personal/globe.toml"), "name = \"Mina's globe\"\n").unwrap();
        let names = |wanted: Option<&str>| -> Vec<String> {
            let mut names: Vec<String> =
                super::companies_in(dir.path(), wanted).into_iter().map(|here| here.company.name).collect();
            names.sort();
            names
        };
        assert_eq!(names(None), ["acme", "kitsune"]);
        assert_eq!(names(Some("Client-Work")), ["acme"]);
        assert_eq!(names(Some("mina's globe")), ["kitsune"]);
        assert!(names(Some("gone")).is_empty());
    }
}
