//! Workflows: a company's standing routines, such as "every Monday, read last week's feedback,
//! pick the top complaint, fix it, and let me approve it before it goes live".
//!
//! A workflow is `companies/{co}/workflows/{id}/workflow.toml`: a name, when it runs, a budget
//! for each run, where it works (a project and a channel, both optional) and its steps in order.
//! A step's number is its place in the list, so reordering can't leave a gap. Each step has a
//! title, a rule (what to do, in the user's words) and who does it: one worker, one of several
//! workers chosen by a rule ("by where the fix is"), or you (an approval).
//!
//! Times are local wall-clock `HH:MM`: "Mondays 09:00" means 09:00 where the Mac is.
//!
//! "Generate" drafts a workflow from a few sentences the way the Hire page drafts a worker: one
//! agent call with no tools ([`crate::hire`]) answers with a JSON object, read by [`parse_draft`].

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Company, write_atomic};

/// The folder of a company's workflows.
pub fn root(company: &Path) -> PathBuf {
    company.join("workflows")
}

pub const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// When a workflow runs. Times are local `HH:MM`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    Weekly { day: String, time: String },
    Daily { time: String },
    /// On day `day` (1 to 31) of each month; a month too short for it runs on its last day.
    Monthly { day: u8, time: String },
    #[default]
    Manual,
}

/// "1st", "2nd", "3rd", "11th", "22nd".
pub fn ordinal(n: u8) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Days in `month` (1 to 12) of `year`.
pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl When {
    /// "Mondays 09:00", "Daily 09:00", "1st of the month 08:00", "Only when you run it".
    pub fn label(&self) -> String {
        match self {
            When::Weekly { day, time } => {
                let mut day = day.clone();
                if let Some(first) = day.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                format!("{day}s {time}")
            },
            When::Daily { time } => format!("Daily {time}"),
            When::Monthly { day, time } => format!("{} of the month {time}", ordinal(*day)),
            When::Manual => "Only when you run it".into(),
        }
    }

    /// The Workflows list's "Runs when": "Mondays, 09:00", "Every day, 02:00", "1st of the
    /// month, 08:00", "When you run it".
    pub fn runs_when(&self) -> String {
        match self {
            When::Weekly { .. } => self.label().replacen(' ', ", ", 1),
            When::Monthly { day, time } => format!("{} of the month, {time}", ordinal(*day)),
            When::Daily { time } => format!("Every day, {time}"),
            When::Manual => "When you run it".into(),
        }
    }
}

/// Who does a step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Who {
    /// One worker, by id.
    Worker { id: String },
    /// One of `options` (worker ids), the one `rule` picks; the step before names it.
    ByWhere { options: Vec<String>, rule: String },
    /// You: the run waits for your approval.
    You,
}

impl Who {
    /// The workers it may go to.
    pub fn workers(&self) -> Vec<&str> {
        match self {
            Who::Worker { id } => vec![id.as_str()],
            Who::ByWhere { options, .. } => options.iter().map(String::as_str).collect(),
            Who::You => Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub title: String,
    #[serde(default)]
    pub rule: String,
    pub who: Who,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorksIn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    /// The folder name; empty for a draft not saved yet.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    /// Dollars a run may spend.
    pub budget_per_run: f64,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub when: When,
    #[serde(default)]
    pub works_in: WorksIn,
    #[serde(default, rename = "step")]
    pub steps: Vec<Step>,
    /// Switched off on the Workflows list: its schedule doesn't start runs until it is on again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

impl Workflow {
    /// The workers it uses, in step order, each once.
    pub fn workers(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for id in self.steps.iter().flat_map(|step| step.who.workers()) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// Whether a step waits for you.
    pub fn asks_you(&self) -> bool {
        self.steps.iter().any(|step| step.who == Who::You)
    }

    /// "4 steps · 3 bots and you".
    pub fn summary(&self) -> String {
        let steps = match self.steps.len() {
            1 => "1 step".to_string(),
            n => format!("{n} steps"),
        };
        let workers = match self.workers().len() {
            0 => String::new(),
            1 => "1 bot".to_string(),
            n => format!("{n} bots"),
        };
        let who = match (workers.is_empty(), self.asks_you()) {
            (true, true) => "you".to_string(),
            (true, false) => "no one yet".to_string(),
            (false, true) => format!("{workers} and you"),
            (false, false) => workers,
        };
        format!("{steps} · {who}")
    }

    pub fn dir(&self, company: &Path) -> PathBuf {
        root(company).join(&self.id)
    }
}

/// What a workflow may name: the company's workers, projects and channels.
#[derive(Clone, Debug, Default)]
pub struct Offer {
    pub company: String,
    /// Hired workers: `(id, name, role)`.
    pub workers: Vec<(String, String, String)>,
    pub projects: Vec<String>,
    pub channels: Vec<String>,
}

impl Offer {
    /// What `company` has now.
    pub fn of(company: &Company) -> Offer {
        Offer {
            company: company.name.clone(),
            workers: company
                .foxes()
                .into_iter()
                .filter(|fox| !fox.pending)
                .map(|fox| (fox.id, fox.name, fox.role.unwrap_or_default()))
                .collect(),
            projects: company.projects().into_iter().map(|project| project.id).collect(),
            channels: crate::channel::open(&company.path).into_iter().map(|channel| channel.name).collect(),
        }
    }

    fn has_worker(&self, id: &str) -> bool {
        self.workers.iter().any(|(known, _, _)| known == id)
    }

    /// A worker's id from its id or its name (any case).
    fn worker_id(&self, text: &str) -> Option<String> {
        let text = text.trim();
        self.workers
            .iter()
            .find(|(id, name, _)| id == text || name.eq_ignore_ascii_case(text) || id.eq_ignore_ascii_case(text))
            .map(|(id, _, _)| id.clone())
    }
}

/// Whether `time` is a 24-hour `HH:MM`.
pub fn valid_time(time: &str) -> bool {
    let Some((h, m)) = time.split_once(':') else { return false };
    h.len() == 2 && m.len() == 2 && h.parse::<u8>().is_ok_and(|h| h < 24) && m.parse::<u8>().is_ok_and(|m| m < 60)
}

/// Checks a workflow against what `offer` has. The first problem, in plain words, naming the
/// step by its number.
pub fn validate(workflow: &Workflow, offer: &Offer) -> Result<(), String> {
    if workflow.name.trim().is_empty() {
        return Err("Give the workflow a name.".into());
    }
    if !(workflow.budget_per_run.is_finite() && workflow.budget_per_run > 0.0) {
        return Err("Set a budget per run above $0.".into());
    }
    match &workflow.when {
        When::Weekly { day, time } => {
            if !DAYS.contains(&day.as_str()) {
                return Err(format!("\"{day}\" isn't a day of the week."));
            }
            if !valid_time(time) {
                return Err(format!("\"{time}\" isn't a time like 09:00."));
            }
        },
        When::Daily { time } if !valid_time(time) => return Err(format!("\"{time}\" isn't a time like 09:00.")),
        When::Monthly { day, time } => {
            if !(1..=31).contains(day) {
                return Err(format!("\"{day}\" isn't a day of the month."));
            }
            if !valid_time(time) {
                return Err(format!("\"{time}\" isn't a time like 09:00."));
            }
        },
        _ => {},
    }
    if workflow.steps.is_empty() {
        return Err("Add at least one step.".into());
    }
    for (ix, step) in workflow.steps.iter().enumerate() {
        let n = ix + 1;
        if step.title.trim().is_empty() {
            return Err(format!("Step {n} needs a title."));
        }
        match &step.who {
            Who::Worker { id } if !offer.has_worker(id) => {
                return Err(format!("Step {n} goes to {id}, who isn't a bot here."));
            },
            Who::ByWhere { options, rule } => {
                if options.len() < 2 {
                    return Err(format!("Step {n} needs two or more bots to choose from."));
                }
                if let Some(id) = options.iter().find(|id| !offer.has_worker(id)) {
                    return Err(format!("Step {n} can go to {id}, who isn't a bot here."));
                }
                if rule.trim().is_empty() {
                    return Err(format!("Step {n} needs a rule for choosing who does it."));
                }
            },
            _ => {},
        }
    }
    if let Some(project) = &workflow.works_in.project
        && !offer.projects.contains(project)
    {
        return Err(format!("There is no project {project}."));
    }
    if let Some(channel) = &workflow.works_in.channel
        && !offer.channels.contains(channel)
    {
        return Err(format!("There is no channel #{channel}."));
    }
    Ok(())
}

/// The company's workflows, by name.
pub fn list(company: &Path) -> Vec<Workflow> {
    let mut out: Vec<Workflow> =
        crate::list_dir(&root(company)).into_iter().filter(|entry| entry.is_dir).filter_map(|entry| load(company, &entry.name).ok()).collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    out
}

/// Workflow `id`.
pub fn load(company: &Path, id: &str) -> Result<Workflow, String> {
    if crate::fox::slug_or(id, "") != id {
        return Err(format!("There is no workflow {id}."));
    }
    let path = root(company).join(id).join("workflow.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| format!("There is no workflow {id}."))?;
    let mut workflow: Workflow = toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    workflow.id = id.to_string();
    Ok(workflow)
}

/// The file text for `workflow`.
pub fn to_toml(workflow: &Workflow) -> Result<String, String> {
    toml::to_string(workflow).map_err(|error| error.to_string())
}

/// Saves a new workflow (checked against the company) under an id made from its name.
pub fn create(company: &Company, workflow: &Workflow) -> Result<Workflow, String> {
    validate(workflow, &Offer::of(company))?;
    let taken: Vec<String> = crate::list_dir(&root(&company.path)).into_iter().map(|entry| entry.name).collect();
    let id = crate::fox::unique_id(&crate::fox::slug_or(&workflow.name, "workflow"), &taken);
    let now = crate::time::now();
    let workflow = Workflow { id, created: now.clone(), updated: now, ..workflow.clone() };
    write(&company.path, &workflow)?;
    Ok(workflow)
}

/// Saves changes to a workflow that exists (checked against the company).
pub fn save(company: &Company, workflow: &Workflow) -> Result<Workflow, String> {
    let old = load(&company.path, &workflow.id)?;
    validate(workflow, &Offer::of(company))?;
    // The On switch is set by [`set_paused`] alone, so saving new steps keeps it.
    let workflow = Workflow { created: old.created, paused: old.paused, updated: crate::time::now(), ..workflow.clone() };
    write(&company.path, &workflow)?;
    Ok(workflow)
}

fn write(company: &Path, workflow: &Workflow) -> Result<(), String> {
    let dir = workflow.dir(company);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let path = dir.join("workflow.toml");
    write_atomic(&path, to_toml(workflow)?.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Switches workflow `id`'s schedule off (`paused`) or on. Unlike [`save`] it isn't checked
/// against the company: a workflow naming a bot who has left can still be switched off.
pub fn set_paused(company: &Path, id: &str, paused: bool) -> Result<Workflow, String> {
    let old = load(company, id)?;
    let workflow = Workflow { paused, updated: crate::time::now(), ..old };
    write(company, &workflow)?;
    Ok(workflow)
}

/// Sets who does each step `(ix, who)` (ix from 0) of workflow `id`, in one write. Like
/// [`set_paused`] it isn't checked against the company, so firing a bot can hand its steps on
/// while another step still names someone who has left.
pub fn set_steps_who(company: &Path, id: &str, changes: &[(usize, Who)]) -> Result<Workflow, String> {
    let mut workflow = load(company, id)?;
    for (ix, who) in changes {
        let name = workflow.name.clone();
        let step = workflow.steps.get_mut(*ix).ok_or_else(|| format!("{name} has no step {}.", ix + 1))?;
        step.who = who.clone();
    }
    workflow.updated = crate::time::now();
    write(company, &workflow)?;
    Ok(workflow)
}

/// Moves workflow `id`'s folder (and its runs) to `trash`.
pub fn delete(company: &Path, id: &str, trash: &Path) -> Result<(), String> {
    let workflow = load(company, id)?;
    let dir = workflow.dir(company);
    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let taken: Vec<String> = crate::list_dir(trash).into_iter().map(|entry| entry.name).collect();
    let target = trash.join(crate::fox::unique_id(&format!("workflow-{id}"), &taken));
    std::fs::rename(&dir, &target).map_err(|error| format!("Could not move {} to the Trash: {error}", dir.display()))
}

/// The most of one attached file sent with a description, and of all of them.
const MAX_FILE: usize = 20_000;
const MAX_FILES: usize = 60_000;
const MAX_DESCRIPTION: usize = 4_000;

/// Attached files as the prompt carries them (the agent has no tools to open them): each
/// file's name and text, cut to fit. A file that isn't text is refused.
pub fn attachments(paths: &[PathBuf]) -> Result<String, String> {
    let mut out = String::new();
    for path in paths {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = std::fs::read(path).map_err(|error| format!("Couldn't read {name}: {error}"))?;
        let text = String::from_utf8(bytes).ok().filter(|text| !text.contains('\0')).ok_or(format!("{name} isn't a text file."))?;
        let room = MAX_FILES.saturating_sub(out.len()).min(MAX_FILE);
        let cut: String = text.chars().take(room).collect();
        let more = if cut.len() < text.len() { "\n[… the rest was cut]" } else { "" };
        out.push_str(&format!("<file name=\"{name}\">\n{cut}{more}\n</file>\n"));
    }
    Ok(out)
}

/// The prompt for "Generate": a workflow from `description` (and attached `files`, as
/// [`attachments`] gives them), naming only what `offer` has.
pub fn draft_prompt(description: &str, files: &str, offer: &Offer) -> String {
    let workers = if offer.workers.is_empty() {
        "(none)".to_string()
    } else {
        offer
            .workers
            .iter()
            .map(|(id, name, role)| if role.is_empty() { format!("{id} ({name})") } else { format!("{id} ({name}, {role})") })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let list = |items: &[String]| if items.is_empty() { "(none)".to_string() } else { items.join(", ") };
    let description: String = description.trim().chars().take(MAX_DESCRIPTION).collect();
    let files = if files.is_empty() { String::new() } else { format!("Files the user attached:\n{files}\n") };
    format!(
        "You are drafting a workflow (a routine run by AI bots, step by step) for the company {company}.\n\
         The user described it:\n\n<description>\n{description}\n</description>\n\n{files}\
         Reply with one JSON object and nothing else, with these keys:\n\
         - \"name\": a short name, a few words\n\
         - \"when\": {{\"kind\": \"weekly\", \"day\": one of {days}, \"time\": \"HH:MM\"}}, or {{\"kind\": \"daily\", \"time\": \"HH:MM\"}}, or {{\"kind\": \"monthly\", \"day\": a day of the month 1 to 31, \"time\": \"HH:MM\"}}, or {{\"kind\": \"manual\"}}\n\
         - \"budget_per_run\": dollars one run may spend, a whole number\n\
         - \"steps\": a list, in order, of {{\"title\": a few words, \"rule\": what to do and when to stop, \"who\": ...}} where \"who\" is \
           {{\"kind\": \"worker\", \"id\": a worker id}}, or {{\"kind\": \"by_where\", \"options\": [two or more worker ids], \"rule\": how the step before picks one}}, \
           or {{\"kind\": \"you\"}} for a step where the user approves before anything goes further\n\
         - \"project\": one of {projects}, or \"\"\n\
         - \"channel\": one of {channels}, or \"\"\n\n\
         Workers (id, then name and role): {workers}\n",
        company = offer.company,
        days = DAYS.join(", "),
        projects = list(&offer.projects),
        channels = list(&offer.channels),
    )
}

#[derive(Deserialize)]
struct RawDraft {
    #[serde(default)]
    name: String,
    #[serde(default)]
    when: Option<serde_json::Value>,
    #[serde(default)]
    budget_per_run: Option<f64>,
    #[serde(default)]
    steps: Vec<RawStep>,
    #[serde(default)]
    project: String,
    #[serde(default)]
    channel: String,
}

#[derive(Deserialize)]
struct RawStep {
    #[serde(default)]
    title: String,
    #[serde(default)]
    rule: String,
    who: serde_json::Value,
}

/// Reads an agent's reply as a draft: the first JSON object in it, with workers named by id or
/// name, checked with [`validate`]. The error is the reason, for "Couldn't draft that: …".
pub fn parse_draft(reply: &str, offer: &Offer) -> Result<Workflow, String> {
    const UNREADABLE: &str = "the reply wasn't a workflow";
    let start = reply.find('{').ok_or(UNREADABLE)?;
    let end = reply.rfind('}').filter(|end| *end > start).ok_or(UNREADABLE)?;
    let raw: RawDraft = serde_json::from_str(&reply[start..=end]).map_err(|_| UNREADABLE.to_string())?;
    let when = match raw.when {
        None => When::Manual,
        Some(value) => serde_json::from_value::<When>(value).map_err(|_| "it gave no schedule I can read".to_string())?,
    };
    let when = match when {
        When::Weekly { day, time } => When::Weekly { day: day.trim().to_lowercase(), time: time.trim().to_string() },
        When::Daily { time } => When::Daily { time: time.trim().to_string() },
        When::Monthly { day, time } => When::Monthly { day, time: time.trim().to_string() },
        When::Manual => When::Manual,
    };
    let mut steps = Vec::new();
    for (ix, raw_step) in raw.steps.into_iter().enumerate() {
        let n = ix + 1;
        let who: Who = serde_json::from_value(raw_step.who).map_err(|_| format!("step {n} doesn't say who does it"))?;
        let worker = |text: &str| offer.worker_id(text).ok_or_else(|| format!("step {n} names {}, who isn't a bot here", text.trim()));
        let who = match who {
            Who::Worker { id } => Who::Worker { id: worker(&id)? },
            Who::ByWhere { options, rule } => Who::ByWhere {
                options: options.iter().map(|id| worker(id)).collect::<Result<Vec<_>, _>>()?,
                rule: rule.trim().to_string(),
            },
            Who::You => Who::You,
        };
        steps.push(Step { title: raw_step.title.trim().chars().take(80).collect(), rule: raw_step.rule.trim().to_string(), who });
    }
    let some = |text: String| Some(text.trim().trim_start_matches('#').to_string()).filter(|text| !text.is_empty());
    let workflow = Workflow {
        name: raw.name.trim().chars().take(80).collect(),
        budget_per_run: raw.budget_per_run.unwrap_or(0.0),
        when,
        works_in: WorksIn { project: some(raw.project), channel: some(raw.channel) },
        steps,
        ..Workflow::default()
    };
    validate(&workflow, offer).map_err(|reason| {
        let mut reason = reason.trim_end_matches('.').to_string();
        if let Some(first) = reason.get_mut(..1) {
            first.make_ascii_lowercase();
        }
        reason
    })?;
    Ok(workflow)
}

/// Why Dry run won't start when the lead's agent can't be held to reading the company's folder
/// ([`crate::agents::Caps::read_only_run`]; Codex's sandbox can't, see [`crate::notes_skill`]).
pub const DRY_RUN_CANT: &str = "Dry runs need an agent that can be held to reading the company's folder";

/// What the lead is told it is doing on a dry run, as its system prompt.
pub const DRY_RUN_SYSTEM: &str = "You are doing a dry run of a workflow: you say, step by step, what each step would do this time, \
     from what is in the company's folder. You change nothing, start no one and send nothing: you can only read. \
     Be concrete (which files, which orders, which complaint) and short.";

/// The one-shot arguments for the lead's dry run: exactly notes' sandbox ([`crate::notes_skill::args`]),
/// reading `company` (its canonical path) and nothing else. An agent that can't be held to it
/// is refused with [`DRY_RUN_CANT`].
pub fn dry_run_args(caps: &crate::agents::Caps, company: &Path) -> Result<Vec<String>, String> {
    crate::notes_skill::args(caps, DRY_RUN_SYSTEM, company)
        .map_err(|error| if error == crate::notes_skill::CANT_READ_ONLY { DRY_RUN_CANT.to_string() } else { error })
}

/// What the lead is asked: the workflow, who is who, and the per-step JSON to reply with.
pub fn dry_run_prompt(workflow: &Workflow, company: &Path, offer: &Offer) -> String {
    let name = |id: &str| offer.workers.iter().find(|(wid, _, _)| wid == id).map(|(_, name, _)| name.clone()).unwrap_or_else(|| id.to_string());
    let steps: Vec<String> = workflow
        .steps
        .iter()
        .enumerate()
        .map(|(ix, step)| {
            let who = match &step.who {
                Who::Worker { id } => name(id),
                Who::ByWhere { options, rule } => {
                    format!("one of {} (picked {})", options.iter().map(|id| name(id)).collect::<Vec<_>>().join(" or "), rule)
                },
                Who::You => "the user, who approves".to_string(),
            };
            format!("{}. {} · {who}\n   {}", ix + 1, step.title, step.rule)
        })
        .collect();
    let works_in = match (&workflow.works_in.project, &workflow.works_in.channel) {
        (Some(project), Some(channel)) => format!("It works in the project {project} and posts in #{channel}.\n"),
        (Some(project), None) => format!("It works in the project {project}.\n"),
        (None, Some(channel)) => format!("It posts in #{channel}.\n"),
        (None, None) => String::new(),
    };
    format!(
        "The company's folder is {folder} (you may only read there).\n\n\
         Dry-run the workflow \"{name}\" ({when}, at most ${budget} a run).\n{works_in}\nIts steps:\n{steps}\n\n\
         Reply with one JSON object and nothing else: {{\"steps\": [one short paragraph per step, in order, saying what it would do this time], \
         \"notes\": anything that would stop it or that the user should know, or \"\"}}.",
        folder = company.display(),
        name = workflow.name,
        when = workflow.when.label(),
        budget = workflow.budget_per_run,
        steps = steps.join("\n"),
    )
}

/// A dry run's report: what each step would do, notes, and what it cost.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DryRun {
    pub steps: Vec<String>,
    pub notes: String,
    /// Millionths of a dollar, when the agent said.
    pub usd_micros: Option<u64>,
}

#[derive(Deserialize)]
struct RawDryRun {
    #[serde(default)]
    steps: Vec<serde_json::Value>,
    #[serde(default)]
    notes: String,
}

/// Reads the lead's reply: one paragraph per step of `n`. The error is the reason, for "Couldn't
/// dry-run that: …".
pub fn parse_dry_run(reply: &str, n: usize) -> Result<(Vec<String>, String), String> {
    const UNREADABLE: &str = "the reply wasn't a step-by-step report";
    let start = reply.find('{').ok_or(UNREADABLE)?;
    let end = reply.rfind('}').filter(|end| *end > start).ok_or(UNREADABLE)?;
    let raw: RawDryRun = serde_json::from_str(&reply[start..=end]).map_err(|_| UNREADABLE.to_string())?;
    let steps: Vec<String> = raw
        .steps
        .iter()
        .map(|step| match step {
            serde_json::Value::String(text) => text.trim().to_string(),
            other => other.get("would").and_then(|text| text.as_str()).unwrap_or_default().trim().to_string(),
        })
        .collect();
    if steps.len() != n || steps.iter().any(String::is_empty) {
        return Err(format!("it reported {} of the {n} steps", steps.iter().filter(|step| !step.is_empty()).count()));
    }
    Ok((steps, raw.notes.trim().to_string()))
}

/// Dry-runs `workflow` (saved or not) with the lead's agent in a fresh folder under `scratch`,
/// reading `company`: a report, and nothing started, sent or written.
pub fn dry_run(
    company: &Path,
    workflow: &Workflow,
    offer: &Offer,
    agent: &crate::notes_skill::Agent,
    scratch: &Path,
    timeout: std::time::Duration,
) -> Result<DryRun, String> {
    if workflow.steps.is_empty() {
        return Err("there are no steps yet".into());
    }
    let canonical = crate::platform::real_path(company).map_err(|error| format!("{}: {error}", company.display()))?;
    // The lead's own model: a dry run reads many files, and the default can be the dearest.
    let mut args = dry_run_args(agent.caps, &canonical)?;
    let env = agent.put_model_on(&mut args)?;
    let out = crate::hire::run_with(agent.program, &args, &dry_run_prompt(workflow, &canonical, offer), agent.path, &env, scratch, timeout)?;
    let (text, usd_micros) = crate::notes_skill::read_reply(agent.caps, &out)?;
    let (steps, notes) = parse_dry_run(&text, workflow.steps.len())?;
    Ok(DryRun { steps, notes, usd_micros })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            company: "Kitsune".into(),
            workers: vec![
                ("reed".into(), "Reed".into(), "ceo".into()),
                ("fern".into(), "Fern".into(), "backend".into()),
                ("wren".into(), "Wren".into(), "frontend".into()),
            ],
            projects: vec!["shop-site".into()],
            channels: vec!["shop-launch".into()],
        }
    }

    fn weekly() -> Workflow {
        Workflow {
            name: "Weekly top complaint".into(),
            budget_per_run: 10.0,
            when: When::Weekly { day: "monday".into(), time: "09:00".into() },
            works_in: WorksIn { project: Some("shop-site".into()), channel: Some("shop-launch".into()) },
            steps: vec![
                Step { title: "Read orders and emails".into(), rule: "Last week's.".into(), who: Who::Worker { id: "reed".into() } },
                Step {
                    title: "Fix it if small".into(),
                    rule: "Under a day, \"else\" file it.\nNo more.".into(),
                    who: Who::ByWhere { options: vec!["fern".into(), "wren".into()], rule: "By where the fix is".into() },
                },
                Step { title: "Approve before live".into(), rule: String::new(), who: Who::You },
            ],
            ..Workflow::default()
        }
    }

    #[test]
    fn a_workflow_round_trips_through_its_file() {
        let workflow = weekly();
        let text = to_toml(&workflow).unwrap();
        assert!(text.contains("[when]\nkind = \"weekly\""), "{text}");
        assert!(text.contains("[[step]]"), "{text}");
        let back: Workflow = toml::from_str(&text).unwrap();
        assert_eq!(back, workflow);
        assert_eq!(workflow.summary(), "3 steps · 3 bots and you");
        assert_eq!(workflow.when.label(), "Mondays 09:00");
        assert_eq!(When::Daily { time: "07:30".into() }.label(), "Daily 07:30");
        assert!(!text.contains("paused"), "on is the default and isn't written: {text}");
    }

    #[test]
    fn runs_when_reads_as_the_list_says_it() {
        assert_eq!(weekly().when.runs_when(), "Mondays, 09:00");
        assert_eq!(When::Daily { time: "02:00".into() }.runs_when(), "Every day, 02:00");
        assert_eq!(When::Manual.runs_when(), "When you run it");
    }

    #[test]
    fn a_monthly_workflow_is_stored_read_and_checked() {
        let monthly = Workflow { when: When::Monthly { day: 1, time: "08:00".into() }, ..weekly() };
        let text = to_toml(&monthly).unwrap();
        assert!(text.contains("[when]\nkind = \"monthly\"\nday = 1\ntime = \"08:00\""), "{text}");
        assert_eq!(toml::from_str::<Workflow>(&text).unwrap(), monthly);
        assert_eq!(monthly.when.label(), "1st of the month 08:00");
        assert_eq!(monthly.when.runs_when(), "1st of the month, 08:00");
        let names: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 31].into_iter().map(ordinal).collect();
        assert_eq!(names, ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "23rd", "31st"]);
        assert_eq!((days_in_month(2026, 2), days_in_month(2028, 2), days_in_month(2100, 2), days_in_month(2000, 2)), (28, 29, 28, 29));
        assert_eq!((days_in_month(2026, 4), days_in_month(2026, 12)), (30, 31));
        let offer = offer();
        assert_eq!(validate(&monthly, &offer), Ok(()));
        assert_eq!(validate(&Workflow { when: When::Monthly { day: 31, time: "23:59".into() }, ..weekly() }, &offer), Ok(()));
        assert_eq!(validate(&Workflow { when: When::Monthly { day: 0, time: "08:00".into() }, ..weekly() }, &offer).unwrap_err(), "\"0\" isn't a day of the month.");
        assert_eq!(validate(&Workflow { when: When::Monthly { day: 32, time: "08:00".into() }, ..weekly() }, &offer).unwrap_err(), "\"32\" isn't a day of the month.");
        assert_eq!(validate(&Workflow { when: When::Monthly { day: 1, time: "8am".into() }, ..weekly() }, &offer).unwrap_err(), "\"8am\" isn't a time like 09:00.");
        let reply = r#"{"name": "Monthly report", "when": {"kind": "monthly", "day": 15, "time": " 08:00 "}, "budget_per_run": 4,
            "steps": [{"title": "Write it", "who": {"kind": "worker", "id": "reed"}}]}"#;
        assert_eq!(parse_draft(reply, &offer).unwrap().when, When::Monthly { day: 15, time: "08:00".into() });
        assert_eq!(parse_draft(&reply.replace("15", "40"), &offer).unwrap_err(), "\"40\" isn't a day of the month");
        assert!(draft_prompt("x", "", &offer).contains("\"kind\": \"monthly\""));
    }

    #[test]
    fn switching_a_workflow_off_and_on_keeps_the_rest_of_it() {
        let root = crate::fixture::loomfox();
        let company = Company::open(&root.path().join(crate::fixture::KS)).unwrap();
        let workflow = Workflow {
            name: "Nightly".into(),
            budget_per_run: 2.0,
            steps: vec![Step { title: "Review".into(), rule: String::new(), who: Who::Worker { id: "ren".into() } }],
            ..Workflow::default()
        };
        let made = create(&company, &workflow).unwrap();
        let off = set_paused(&company.path, &made.id, true).unwrap();
        assert!(off.paused);
        let read = load(&company.path, &made.id).unwrap();
        assert!(read.paused && read.created == made.created && read.steps == made.steps);
        assert!(std::fs::read_to_string(made.dir(&company.path).join("workflow.toml")).unwrap().contains("paused = true"));
        assert!(!set_paused(&company.path, &made.id, false).unwrap().paused);
        assert!(!load(&company.path, &made.id).unwrap().paused);
        // Saving new steps (a draft that never read `paused`) keeps it switched off.
        set_paused(&company.path, &made.id, true).unwrap();
        let saved = save(&company, &Workflow { name: "Nightly checks".into(), ..made.clone() }).unwrap();
        assert!(saved.paused && load(&company.path, &made.id).unwrap().paused);
        assert!(set_paused(&company.path, "../nope", true).is_err());
    }

    #[test]
    fn validation_names_the_first_problem_by_step_number() {
        let offer = offer();
        assert_eq!(validate(&weekly(), &offer), Ok(()));
        let with = |edit: &dyn Fn(&mut Workflow)| {
            let mut workflow = weekly();
            edit(&mut workflow);
            validate(&workflow, &offer).unwrap_err()
        };
        assert_eq!(with(&|w| w.budget_per_run = 0.0), "Set a budget per run above $0.");
        assert_eq!(with(&|w| w.budget_per_run = f64::NAN), "Set a budget per run above $0.");
        assert_eq!(with(&|w| w.steps.clear()), "Add at least one step.");
        assert_eq!(with(&|w| w.steps[0].who = Who::Worker { id: "ivy".into() }), "Step 1 goes to ivy, who isn't a bot here.");
        assert_eq!(
            with(&|w| w.steps[1].who = Who::ByWhere { options: vec!["fern".into()], rule: "x".into() }),
            "Step 2 needs two or more bots to choose from."
        );
        assert_eq!(
            with(&|w| w.steps[1].who = Who::ByWhere { options: vec!["fern".into(), "wren".into()], rule: " ".into() }),
            "Step 2 needs a rule for choosing who does it."
        );
        assert_eq!(with(&|w| w.when = When::Daily { time: "25:00".into() }), "\"25:00\" isn't a time like 09:00.");
        assert_eq!(with(&|w| w.when = When::Weekly { day: "funday".into(), time: "09:00".into() }), "\"funday\" isn't a day of the week.");
        assert_eq!(with(&|w| w.works_in.project = Some("nope".into())), "There is no project nope.");
        assert_eq!(with(&|w| w.works_in.channel = Some("nope".into())), "There is no channel #nope.");
    }

    #[test]
    fn create_list_save_and_delete_in_a_company() {
        let root = crate::fixture::loomfox();
        let company = Company::open(&root.path().join(crate::fixture::KS)).unwrap();
        let mut workflow = Workflow {
            name: "Weekly review".into(),
            budget_per_run: 5.0,
            steps: vec![
                Step { title: "Review".into(), rule: String::new(), who: Who::Worker { id: "ren".into() } },
                Step { title: "Approve".into(), rule: String::new(), who: Who::You },
            ],
            ..Workflow::default()
        };
        // A pending or unknown worker is refused, and nothing is written.
        let bad = Workflow { steps: vec![Step { title: "x".into(), rule: String::new(), who: Who::Worker { id: "ghost".into() } }], ..workflow.clone() };
        assert!(create(&company, &bad).is_err());
        assert!(list(&company.path).is_empty());
        let made = create(&company, &workflow).unwrap();
        assert_eq!(made.id, "weekly-review");
        assert!(!made.created.is_empty() && made.created == made.updated);
        let again = create(&company, &workflow).unwrap();
        assert_eq!(again.id, "weekly-review-2");
        assert_eq!(list(&company.path).iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["weekly-review", "weekly-review-2"]);
        workflow = Workflow { id: made.id.clone(), budget_per_run: 7.0, ..made.clone() };
        let saved = save(&company, &workflow).unwrap();
        assert_eq!((saved.created.as_str(), load(&company.path, "weekly-review").unwrap().budget_per_run), (made.created.as_str(), 7.0));
        assert!(load(&company.path, "../weekly-review").is_err());
        let trash = root.path().join("trash");
        delete(&company.path, "weekly-review", &trash).unwrap();
        assert!(trash.join("workflow-weekly-review/workflow.toml").is_file());
        assert_eq!(list(&company.path).len(), 1);
    }

    #[test]
    fn a_draft_names_workers_by_id_or_name_and_says_why_it_fails() {
        let offer = offer();
        let reply = r##"Sure:
{"name": "Weekly top complaint", "when": {"kind": "weekly", "day": "Monday", "time": "09:00"}, "budget_per_run": 10,
 "steps": [{"title": "Read", "rule": "Last week", "who": {"kind": "worker", "id": "Reed"}},
           {"title": "Fix", "rule": "Small only", "who": {"kind": "by_where", "options": ["fern", "Wren"], "rule": "By where the fix is"}},
           {"title": "Approve", "who": {"kind": "you"}}],
 "project": "shop-site", "channel": "#shop-launch"}"##;
        let draft = parse_draft(reply, &offer).unwrap();
        assert_eq!(draft.when, When::Weekly { day: "monday".into(), time: "09:00".into() });
        assert_eq!(draft.steps[0].who, Who::Worker { id: "reed".into() });
        assert_eq!(draft.steps[1].who.workers(), ["fern", "wren"]);
        assert_eq!(draft.works_in.channel.as_deref(), Some("shop-launch"));
        assert_eq!(parse_draft("no idea", &offer).unwrap_err(), "the reply wasn't a workflow");
        let ghost = reply.replace("\"Reed\"", "\"Ivy\"");
        assert_eq!(parse_draft(&ghost, &offer).unwrap_err(), "step 1 names Ivy, who isn't a bot here");
        let free = reply.replace("\"budget_per_run\": 10", "\"budget_per_run\": 0");
        assert_eq!(parse_draft(&free, &offer).unwrap_err(), "set a budget per run above $0");
    }

    #[test]
    fn attached_files_go_in_the_prompt_and_binaries_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("complaints.csv");
        std::fs::write(&csv, "order,complaint\n1,late\n").unwrap();
        let text = attachments(std::slice::from_ref(&csv)).unwrap();
        assert!(text.contains("<file name=\"complaints.csv\">\norder,complaint\n1,late\n"), "{text}");
        let prompt = draft_prompt("Every Monday", &text, &offer());
        assert!(prompt.contains("1,late") && prompt.contains("fern (Fern, backend)") && prompt.contains("shop-site"), "{prompt}");
        let png = dir.path().join("a.png");
        std::fs::write(&png, [0x89, b'P', b'N', b'G', 0, 1]).unwrap();
        assert_eq!(attachments(&[png]).unwrap_err(), "a.png isn't a text file.");
    }

    #[test]
    fn a_dry_run_is_notes_sandbox_exactly_and_refuses_codex() {
        // A plain absolute path on this platform: the read rule needs one.
        let company = Path::new(if cfg!(windows) { r"C:\home\me\companies\co" } else { "/home/me/companies/co" });
        let claude = crate::agents::CLAUDE;
        assert_eq!(dry_run_args(&claude, company).unwrap(), crate::notes_skill::args(&claude, DRY_RUN_SYSTEM, company).unwrap());
        assert_eq!(dry_run_args(&crate::agents::CODEX, company).unwrap_err(), DRY_RUN_CANT);
        assert_eq!(dry_run_args(&crate::agents::GEMINI, company).unwrap_err(), DRY_RUN_CANT);
        assert_eq!(dry_run_args(&crate::agents::NONE, company).unwrap_err(), DRY_RUN_CANT);
        let prompt = dry_run_prompt(&weekly(), company, &offer());
        assert!(prompt.contains(&format!("{} (you may only read there)", company.display())) && prompt.contains("3. Approve before live · the user"), "{prompt}");
        assert!(prompt.contains("one of Fern or Wren (picked By where the fix is)"), "{prompt}");
    }

    #[test]
    fn a_dry_run_reply_needs_every_step() {
        let reply = "Here: {\"steps\": [\"Read 41 orders.\", {\"would\": \"Fern fixes the hidden button.\"}, \"Asks you.\"], \"notes\": \"\"}";
        assert_eq!(parse_dry_run(reply, 3).unwrap().0[1], "Fern fixes the hidden button.");
        assert_eq!(parse_dry_run("{\"steps\": [\"Only one.\"]}", 3).unwrap_err(), "it reported 1 of the 3 steps");
        assert_eq!(parse_dry_run("no", 3).unwrap_err(), "the reply wasn't a step-by-step report");
    }

    #[cfg(unix)]
    #[test]
    fn a_dry_run_reads_only_and_writes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (company, bin, scratch) = (tmp.path().join("co"), tmp.path().join("bin"), tmp.path().join("scratch"));
        for dir in [&company, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let program = bin.join("claude");
        let reply = r#"{"type":"result","is_error":false,"result":"{\"steps\":[\"a\",\"b\",\"c\"],\"notes\":\"n\"}","total_cost_usd":0.03}"#;
        std::fs::write(&program, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\ncat > /dev/null\nprintf '%s' '{reply}'\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let agent = crate::notes_skill::Agent { caps: &crate::agents::CLAUDE, program: &program, path: "/usr/bin:/bin", model: "haiku", ollama: None };
        let report = dry_run(&company, &weekly(), &offer(), &agent, &scratch, std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(report, DryRun { steps: vec!["a".into(), "b".into(), "c".into()], notes: "n".into(), usd_micros: Some(30_000) });
        let args = std::fs::read_to_string(bin.join("claude.args")).unwrap();
        assert!(args.contains("--setting-sources\n\n") && args.contains("--tools\nRead,Grep,Glob\n"), "{args}");
        assert!(args.ends_with("--model\nhaiku\n"), "the lead's model: {args}");
        assert_eq!(std::fs::read_dir(&company).unwrap().count(), 0, "nothing written in the company");
        let codex = crate::notes_skill::Agent { caps: &crate::agents::CODEX, ..agent };
        std::fs::remove_file(bin.join("claude.args")).unwrap();
        assert_eq!(dry_run(&company, &weekly(), &offer(), &codex, &scratch, std::time::Duration::from_secs(10)).unwrap_err(), DRY_RUN_CANT);
        assert!(!bin.join("claude.args").exists(), "codex never ran");
    }

    /// A lead on Ollama dry-runs on Ollama: its tag, never its cloud model, Ollama's environment
    /// in the process and in the one --settings.
    #[cfg(unix)]
    #[test]
    fn a_lead_on_ollama_dry_runs_on_ollama() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (company, bin, scratch) = (tmp.path().join("co"), tmp.path().join("bin"), tmp.path().join("scratch"));
        for dir in [&company, &bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let program = bin.join("claude");
        let reply = r#"{"type":"result","is_error":false,"result":"{\"steps\":[\"a\",\"b\",\"c\"],\"notes\":\"n\"}"}"#;
        std::fs::write(
            &program,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\nenv > \"$0.env\"\ncat > /dev/null\nprintf '%s' '{reply}'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = crate::ollama::Run { host: crate::ollama::DEFAULT_HOST.into(), model: "qwen3:8b".into() };
        let agent = crate::notes_skill::Agent { caps: &crate::agents::CLAUDE, program: &program, path: "/usr/bin:/bin", model: "opus", ollama: Some(&run) };
        dry_run(&company, &weekly(), &offer(), &agent, &scratch, std::time::Duration::from_secs(10)).unwrap();
        let args = std::fs::read_to_string(bin.join("claude.args")).unwrap();
        assert!(args.ends_with("--model\nqwen3:8b\n") && !args.contains("opus"), "{args}");
        let lines: Vec<&str> = args.lines().collect();
        assert_eq!(lines.iter().filter(|line| **line == "--settings").count(), 1, "{args}");
        let settings: serde_json::Value = serde_json::from_str(lines[lines.iter().position(|line| *line == "--settings").unwrap() + 1]).unwrap();
        assert_eq!(settings["disableAllHooks"], true);
        assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], crate::ollama::DEFAULT_HOST);
        let env = std::fs::read_to_string(bin.join("claude.env")).unwrap();
        for line in ["ANTHROPIC_BASE_URL=http://127.0.0.1:11434", "ANTHROPIC_AUTH_TOKEN=ollama", "ANTHROPIC_API_KEY=", "CLAUDE_CODE_SUBAGENT_MODEL=qwen3:8b"] {
            assert!(env.lines().any(|var| var == line), "{line} in {env}");
        }
    }
}
