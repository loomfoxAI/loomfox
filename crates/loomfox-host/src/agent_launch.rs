//! Starting an agent on a project or a task (`loomfox agent launch`): its session is built from
//! the company's own settings (the worker's agent, its setup, the folder's trust) and started in
//! the session host. The command line calls [`launch`] itself outside every session; inside one
//! it asks the session host to ([`crate::client::wake`]), which builds the run the same way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use loomfox_agents::catalog;
use loomfox_core::agents::AgentsFile;
use loomfox_agents::session::SessionFile;
use loomfox_core::Company;
use loomfox_core::dispatch;
use loomfox_core::Project;
use loomfox_core::project::ProjectKind;
use loomfox_core::task::{self, Task, TaskStatus};
use loomfox_term::GridSize;
use serde_json::{Value, json};

use crate::client::Host;
use crate::launch;

/// What to start: on `project`, or on its task `task`, as `fox` (else the task's), with
/// `agent` (else the task's, the worker's own, or the default installed one) and `prompt`
/// (else the task's own).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    pub project: String,
    pub task: Option<String>,
    pub agent: Option<String>,
    pub fox: Option<String>,
    pub prompt: Option<String>,
}

impl Ask {
    pub fn to_json(&self) -> Value {
        json!({ "project": self.project, "task": self.task, "agent": self.agent, "fox": self.fox, "prompt": self.prompt })
    }

    pub fn from_json(value: &Value) -> Option<Ask> {
        let text = |key: &str| value[key].as_str().map(str::to_string);
        Some(Ask { project: text("project")?, task: text("task"), agent: text("agent"), fox: text("fox"), prompt: text("prompt") })
    }
}

/// What [`launch`] started.
#[derive(Clone, Debug, PartialEq)]
pub struct Launched {
    pub dispatch: u32,
    pub session: u64,
    pub pid: u32,
    pub agent: String,
    pub agent_name: String,
    pub fox: Option<String>,
    pub project: String,
    pub project_name: String,
    /// Its task's key and title.
    pub task: Option<(String, String)>,
    pub folder: PathBuf,
    pub session_file: PathBuf,
}

impl Launched {
    pub fn to_json(&self) -> Value {
        json!({
            "dispatch": self.dispatch,
            "session": self.session,
            "pid": self.pid,
            "agent": self.agent,
            "agent_name": self.agent_name,
            "fox": self.fox,
            "project": self.project,
            "project_name": self.project_name,
            "task": self.task.as_ref().map(|(key, _)| key.clone()),
            "task_title": self.task.as_ref().map(|(_, title)| title.clone()),
            "folder": self.folder,
            "session_file": self.session_file,
        })
    }

    pub fn from_json(value: &Value) -> Option<Launched> {
        let text = |key: &str| value[key].as_str().map(str::to_string);
        Some(Launched {
            dispatch: u32::try_from(value["dispatch"].as_u64()?).ok()?,
            session: value["session"].as_u64()?,
            pid: u32::try_from(value["pid"].as_u64()?).ok()?,
            agent: text("agent")?,
            agent_name: text("agent_name").unwrap_or_default(),
            fox: text("fox"),
            project: text("project")?,
            project_name: text("project_name").unwrap_or_default(),
            task: text("task").map(|key| (key, text("task_title").unwrap_or_default())),
            folder: PathBuf::from(text("folder")?),
            session_file: PathBuf::from(text("session_file")?),
        })
    }
}

fn project(company: &Company, id: &str) -> Result<Project, String> {
    let dir = loomfox_core::project::project_dir(&company.path, id)?;
    if !dir.is_dir() || Project::open(&dir).removed {
        let ids: Vec<String> = company.projects().into_iter().map(|project| project.id).collect();
        return Err(format!("No project \"{id}\" in {}. Projects: {}.", company.name, ids.join(", ")));
    }
    Ok(Project::open(dir))
}

fn assignable(company: &Company, id: &str) -> Result<loomfox_core::Fox, String> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return Err(format!("\"{id}\" isn't a bot id."));
    }
    let foxes = company.foxes();
    let fox = foxes.iter().find(|fox| fox.id == id).cloned().ok_or_else(|| {
        let ids: Vec<String> = foxes.iter().map(|fox| fox.id.clone()).collect();
        format!("No bot \"{id}\" in {}. Bots: {}.", company.name, ids.join(", "))
    })?;
    match loomfox_core::org::blocked(&foxes, id) {
        Some(why) => Err(why),
        None => Ok(fox),
    }
}

/// Starts an agent as `ask` says, in the session host `host` gives, with the agents of `globe`
/// (the company's). `by` is who handed it out (a bot, else you). Returns what was started.
pub fn launch(host: impl FnOnce() -> Result<Arc<Host>, String>, globe: &Path, company: &Company, ask: &Ask, by: Option<String>) -> Result<Launched, String> {
    let project = project(company, &ask.project)?;
    let ids: Vec<String> = company.foxes().into_iter().map(|fox| fox.id).collect();
    let mut task: Option<Task> = match &ask.task {
        Some(key) => Some(task::get(&project, &ids, key)?),
        None => None,
    };
    if let Some(item) = &task {
        if matches!(item.status, TaskStatus::Done | TaskStatus::Discarded) {
            return Err(format!("Task {} is {}; there's nothing to work on.", item.key, item.status.label()));
        }
        // The task's own folder, made now if it has none; folder projects run in the project.
        if !item.started() || item.status == TaskStatus::Todo {
            task = Some(task::start(&project, item)?);
        }
    }
    let folder = match &task {
        Some(item) => item.dir.clone(),
        None if project.kind == ProjectKind::Code => project.repo().ok_or("The project has no repository.")?,
        None => project.work_dir(),
    };
    let fox = ask.fox.clone().or_else(|| task.as_ref().and_then(|item| item.fox.clone()));
    let found = fox.as_deref().map(|fox| assignable(company, fox)).transpose()?;
    // Not named: the task's agent, then the worker's own (a Codex worker runs Codex), then the
    // default installed agent (catalog::default_agent).
    let agents = catalog::agents(&AgentsFile::load(&AgentsFile::path(globe)).unwrap_or_default());
    let named = ask
        .agent
        .clone()
        .or_else(|| task.as_ref().and_then(|item| item.agent.clone()))
        .or_else(|| found.as_ref().map(|found| found.agent.trim().to_string()).filter(|agent| !agent.is_empty()));
    let mut spec = match named {
        Some(agent_id) => agents.iter().find(|spec| spec.id == agent_id).cloned().ok_or_else(|| format!("No agent \"{agent_id}\"; see `loomfox agent installed`."))?,
        None => catalog::default_agent(&agents, &catalog::detect_fresh(&agents, None), None).ok_or_else(|| catalog::no_agent_message(&agents))?,
    };
    // Another agent than the bot's own (named, or the task's): a run the caller chose.
    let chosen = found.as_ref().is_some_and(|found| crate::summon::agent_for(globe, company, &found.id).map(|own| own.id) != Ok(spec.id.clone()));
    if let Some(found) = &found {
        if let Some(refusal) = loomfox_core::usage::launch_refusal(&company.path, &found.id) {
            return Err(refusal);
        }
        if found.paused_reason.as_deref() == Some("budget") {
            return Err(format!(
                "{} is paused at its monthly budget; raise the budget in Loomfox (or `loomfox worker set {} --monthly-usd N`) first.",
                found.name, found.id
            ));
        }
    }
    let prompt = ask.prompt.clone().or_else(|| {
        task.as_ref().map(|item| {
            let ask = if item.body.trim().is_empty() { item.title.clone() } else { format!("{}\n\n{}", item.title, item.body.trim()) };
            // In a project that lands on main, the bot leaves merging to your approval.
            let ask = match loomfox_core::land::bot_note(&project) {
                Some(note) => format!("{ask}\n\n{note}"),
                None => ask,
            };
            // Said with the task itself: a worker that only answers in its terminal wakes nobody.
            format!("{ask}\n\n{}", dispatch::FINISH)
        })
    });
    // A bot's run in a folder its agent hasn't been told to trust is held, never started into
    // the agent's question: it waits for you in Needs you and starts when you allow it.
    let trusted = match &found {
        Some(found) => {
            let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
            match crate::summon::project_trust(&claude_json, company, &project, &folder, &found.id, &spec) {
                Ok(args) => {
                    crate::summon::closed(loomfox_core::approval::project_allowed(&company.path, &found.id, &project.id));
                    args
                },
                Err(crate::summon::Why::NeedsOk) => {
                    let ask = loomfox_core::approval::AccessRequest {
                        fox: found.id.clone(),
                        agent: spec.name.clone(),
                        target: folder.to_string_lossy().into_owned(),
                        place: project.name.clone(),
                        project: Some(project.id.clone()),
                        task: task.as_ref().map(|item| item.key.clone()),
                        prompt: prompt.clone(),
                        ..loomfox_core::approval::AccessRequest::default()
                    };
                    let new = loomfox_core::approval::NewAccessRequest { ask, name: found.name.clone(), channel: None };
                    loomfox_core::approval::ask_folder(&company.path, &new)?;
                    return Err(format!("{} {}.", found.name, crate::summon::HELD));
                },
                Err(why) => return Err(crate::summon::Refusal { name: found.name.clone(), why }.line()),
            }
        },
        None => loomfox_core::worker::trust_args(spec.caps, &project, &folder),
    };
    let file = SessionFile::new(&project.sessions_dir()).map_err(|error| format!("Could not make a session file: {error}"))?;
    // The worker's model, instructions, connectors and skills come first, before the prompt;
    // for an agent with no flag for instructions, they go before its first prompt.
    let mut setup = loomfox_core::worker::SessionSetup::default();
    if let Some(fox) = &fox {
        let skills = crate::dir().map(|dir| loomfox_core::session_skills::scratch(&dir));
        let session = skills.as_deref().map(|scratch| (scratch, file.id.as_str()));
        setup = loomfox_core::worker::session_args(&company.path, fox, &spec.id, spec.caps, &project.sessions_dir(), session)?;
        // Kept with the session, so its connectors' config file goes when it ends.
        if let Err(error) = loomfox_core::dispatch::record_launch_servers(&file.path, &company.path, &setup.servers, setup.user_setup, setup.mcp_config.as_deref()) {
            if let Some(config) = &setup.mcp_config {
                let _ = std::fs::remove_file(config);
            }
            return Err(error);
        }
        setup.put_on(&mut spec.args, &mut spec.env);
    }
    spec.args.splice(0..0, trusted);
    // An agent that takes the first prompt as an argument gets it there; others get it typed in.
    let mut typed = None;
    let mut prompt_arg = false;
    if let Some(prompt) = setup.prompt(prompt) {
        if catalog::takes_prompt(&spec) {
            spec.args.push(prompt);
            prompt_arg = true;
        } else {
            typed = Some(prompt);
        }
    }
    // Every launched agent is a dispatch: a number other sessions can mail, and (with a worker)
    // a private copy of the worker's memory, merged back at `done`.
    let run = dispatch::start(
        &company.path,
        dispatch::NewRun {
            project: &project,
            task: task.as_ref().map(|item| item.id.clone().unwrap_or_else(|| item.key.clone())),
            worker: fox.clone(),
            by: Some(by.unwrap_or_else(|| loomfox_core::fox::GOD.to_string())),
            goal: task.as_ref().and_then(|item| item.goal),
            channel: None,
            agent: spec.id.clone(),
            session_id: file.id.clone(),
            session_file: file.path.clone(),
        },
    )?;
    let mut env = HashMap::new();
    env.insert("LOOMFOX_DISPATCH".to_string(), run.n.to_string());
    if let Some(memory) = &run.memory {
        env.insert("LOOMFOX_MEMORY".to_string(), memory.to_string_lossy().into_owned());
    }
    env.insert("LOOMFOX_COMPANY".to_string(), company.name.clone());
    env.insert("LOOMFOX_PROJECT".to_string(), project.id.clone());
    if let Some(fox) = &fox {
        env.insert("LOOMFOX_FOX".to_string(), fox.clone());
    }
    if let Some(item) = &task {
        env.insert("LOOMFOX_TASK".to_string(), item.key.clone());
    }
    let plan = launch::plan(Some(&spec), folder.clone(), env, Some(&file.path));
    let context = launch::Context {
        session_id: file.id.clone(),
        session_path: Some(file.path.clone()),
        fox: fox.clone(),
        company: Some(company.name.clone()),
        project: Some(project.id.clone()),
        task: task.as_ref().map(|item| item.key.clone()),
        prompt_arg,
    };
    launch::record_start(&plan, &context).map_err(|error| format!("Could not write {}: {error}", file.path.display()))?;
    let mut meta = launch::meta(&plan, &context);
    if chosen {
        meta["chosen_agent"] = json!(true);
    }
    let host = host()?;
    // Before it launches: from then on its bot changes the task too, and a write of ours could
    // undo what it just wrote.
    if let Some(item) = &task
        && item.agent.as_deref() != Some(spec.id.as_str())
        && let Err(error) = task::set_agent(&project, item, Some(&spec.id))
    {
        eprintln!("loomfox: the task still names its earlier agent: {error}");
    }
    let (_terminal, info) = match host.spawn(&plan.spec, GridSize::default(), meta) {
        Ok(spawned) => spawned,
        Err(error) => {
            loomfox_core::run_end::end(&company.path, run, loomfox_core::run_end::How::SpawnFailed);
            return Err(format!("Could not start {}: {error}", spec.name));
        },
    };
    if let Some(text) = typed {
        std::thread::sleep(Duration::from_millis(1500));
        let mut bytes = loomfox_term::sanitize_paste(&text).into_bytes();
        bytes.push(b'\r');
        // Loomfox's typing, not yours: held at a trust prompt, never typed into it.
        if !crate::summon::at_trust(&host, info.id) {
            let _ = host.inject(info.id, &bytes);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    host.close();
    Ok(Launched {
        dispatch: run.n,
        session: info.id,
        pid: info.pid,
        agent: spec.id.clone(),
        agent_name: spec.name.clone(),
        fox,
        project: project.id.clone(),
        project_name: project.name.clone(),
        task: task.as_ref().map(|item| (item.key.clone(), item.title.clone())),
        folder,
        session_file: file.path,
    })
}
