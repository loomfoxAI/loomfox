//! A new company with everything the New company page asked for, made in one go: its name and
//! icon, settings copied from another company, a first goal and channel name, a CEO or not, a
//! monthly budget, projects shared from other companies and connectors from the list. If any
//! part fails, the half-made company folder is removed, so nothing is left behind.

use crate::platform::RealPath;
use std::path::{Path, PathBuf};

use crate::fox::{self, NewFox, Portrait};
use crate::project::{IconKind, ProjectIcon};

/// Who works on the company at first.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Team {
    /// A CEO (role `ceo`) reporting to you, on `agent`, who drafts the first hires and tasks.
    Ceo { name: String, agent: String, portrait: Option<Portrait> },
    /// You hire workers yourself, from the Hire page.
    Pick,
    /// Nobody yet.
    #[default]
    JustMe,
}

/// What the New company page collected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewCompany {
    pub name: String,
    /// Letters with a colour, or a picture (`value` a path; it is copied in as `icon.{ext}`).
    pub icon: Option<ProjectIcon>,
    /// Another company's folder: its skills, connectors and budget rules are copied. Never its
    /// tasks, chats, workers or projects.
    pub copy_from: Option<PathBuf>,
    /// The first goal, one sentence.
    pub goal: String,
    /// The first channel's name (without `#`), kept in `company.toml` until channels exist.
    pub channel: String,
    pub team: Team,
    /// Whole dollars a month for the whole company; None keeps any copied budget, else none.
    pub monthly_usd: Option<f64>,
    /// Project folders in other companies to share with this one.
    pub projects: Vec<PathBuf>,
    /// Folders of your own, added as projects where they are (code when a git repository's top
    /// folder).
    pub folders: Vec<PathBuf>,
    /// Connector ids from the bundled list.
    pub connectors: Vec<String>,
}

/// What [`create`] made.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub dir: PathBuf,
    /// The first goal's number.
    pub goal: Option<u32>,
    /// The CEO's worker id.
    pub ceo: Option<String>,
}

/// The share of the monthly budget that alerts, unless a copied company has its own.
pub const SOFT_ALERT_PCT: u64 = 80;

/// The CEO's brief: the goal, in its memory, where onboarding's "Send to Reed" puts it.
pub const BRIEF_FILE: &str = "brief.md";

/// A channel name from a sentence: its first two words that say something, lowercase, joined
/// by `-` ("Launch an online shop for mugs" → `launch-online`). Empty for an empty sentence.
pub fn channel_name(sentence: &str) -> String {
    const SKIP: [&str; 24] = [
        "a", "an", "the", "and", "or", "for", "of", "to", "in", "on", "at", "by", "with", "from", "our", "my", "your",
        "we", "i", "is", "are", "be", "before", "new",
    ];
    let words: Vec<String> = sentence
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut picked: Vec<&str> = words.iter().map(String::as_str).filter(|word| !SKIP.contains(word)).take(2).collect();
    if picked.is_empty() {
        picked = words.iter().map(String::as_str).take(2).collect();
    }
    let name = picked.join("-");
    name.chars().take(32).collect::<String>().trim_end_matches('-').to_string()
}

/// A channel name as typed, cleaned: lowercase letters, digits and `-`, no leading `#`.
pub fn clean_channel(text: &str) -> String {
    let mut out = String::new();
    for ch in text.trim().trim_start_matches('#').chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.chars().take(32).collect::<String>().trim_end_matches('-').to_string()
}

/// Makes the company in `globe`. Refuses an empty or taken name before touching anything.
pub fn create(globe: &Path, new: &NewCompany) -> Result<Made, String> {
    let dir = crate::project::create_company(globe, &new.name)?;
    match fill(&dir, new) {
        Ok(made) => Ok(made),
        Err(error) => {
            // Only ever the folder made just now.
            let _ = std::fs::remove_dir_all(&dir);
            Err(error)
        },
    }
}

fn fill(dir: &Path, new: &NewCompany) -> Result<Made, String> {
    let file = dir.join("company.toml");
    if let Some(icon) = &new.icon {
        let mut icon = icon.clone();
        if icon.kind == IconKind::Avatar {
            let source = PathBuf::from(&icon.value);
            let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or("png").to_lowercase();
            let name = format!("icon.{ext}");
            std::fs::copy(&source, dir.join(&name)).map_err(|error| format!("{}: {error}", source.display()))?;
            icon.value = name;
        }
        fox::set_top_level_value(&file, "icon", icon.to_toml())?;
    }
    if let Some(from) = &new.copy_from {
        copy_settings(from, dir)?;
    }
    if let Some(monthly) = new.monthly_usd {
        // A copied alert share stays; only the amount is the one typed.
        let pct = crate::usage::budget_settings(&file).map_or(SOFT_ALERT_PCT, |budget| budget.soft_alert_pct);
        crate::usage::set_company_budget(dir, monthly, pct)?;
    }
    let goal = match new.goal.trim() {
        "" => None,
        sentence => Some(crate::goal::create(dir, sentence, "")?.n),
    };
    let channel = clean_channel(&new.channel);
    if !channel.is_empty() {
        fox::set_top_level(&file, "first_channel", &channel)?;
        let members = crate::Company::open(dir).map(|company| company.foxes().into_iter().map(|fox| fox.id).collect()).unwrap_or_default();
        crate::channel::create(dir, &crate::channel::NewChannel { name: channel.clone(), goal, members, ..Default::default() })?;
    }
    for id in &new.connectors {
        let entry = crate::worker::entry(id).ok_or_else(|| format!("{id} isn't in the connectors list."))?;
        crate::worker::add_connector(dir, crate::worker::Connector::from_entry(entry, false))?;
    }
    for project in &new.projects {
        share_project(dir, project)?;
    }
    for folder in &new.folders {
        add_folder(dir, folder)?;
    }
    let ceo = match &new.team {
        Team::Ceo { name, agent, portrait } => {
            let made = fox::create_fox(
                dir,
                &NewFox {
                    name: name.clone(),
                    role: "CEO".into(),
                    reports_to: fox::GOD.into(),
                    agent: agent.clone(),
                    portrait: portrait.clone(),
                    soul: fox::soul_starter(name),
                    ..NewFox::default()
                },
            )?;
            if !new.goal.trim().is_empty() {
                let brief = made.join("memories").join(BRIEF_FILE);
                crate::write_atomic(&brief, format!("# What we're building\n\n{}\n", new.goal.trim()).as_bytes())
                    .map_err(|error| format!("{}: {error}", brief.display()))?;
            }
            made.file_name().map(|id| id.to_string_lossy().to_string())
        },
        Team::Pick | Team::JustMe => None,
    };
    Ok(Made { dir: dir.to_path_buf(), goal, ceo })
}

/// Copies `from`'s skills (links stay links), connectors and `[budget]` into `to`.
fn copy_settings(from: &Path, to: &Path) -> Result<(), String> {
    for entry in crate::list_dir(&from.join("skills")) {
        let source = from.join("skills").join(&entry.name);
        let Ok(meta) = std::fs::symlink_metadata(&source) else { continue };
        let mode = if meta.file_type().is_symlink() { crate::skills::Mode::Link } else { crate::skills::Mode::Copy };
        // A link whose skill is gone is skipped rather than failing the whole company.
        if source.real_path().is_err() {
            continue;
        }
        crate::skills::add_skill(to, &source, mode)?;
    }
    for connector in crate::worker::connectors(from) {
        crate::worker::add_connector(to, connector)?;
    }
    let budget = crate::read_regular(&from.join("company.toml"))
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get("budget").and_then(|budget| budget.as_table()).cloned());
    for (key, value) in budget.into_iter().flatten() {
        fox::set_table_value(&to.join("company.toml"), "budget", &key, value)?;
    }
    Ok(())
}

/// Shares a project of another company with `company`: a new entry whose files are the same
/// repository or folder (`repo = …` in its `project.toml`), so nothing is copied or moved.
pub fn share_project(company: &Path, source: &Path) -> Result<PathBuf, String> {
    let project = crate::Project::open(source.to_path_buf());
    let files = shared_files(&project).ok_or_else(|| format!("{} has no files to share.", project.name))?;
    let projects = company.join("projects");
    let taken: Vec<String> = crate::subdirs(&projects).into_iter().map(|(id, _)| id).collect();
    let id = fox::unique_id(&project.id, &taken);
    let dir = projects.join(&id);
    std::fs::create_dir_all(dir.join("tasks")).map_err(|error| format!("{}: {error}", dir.display()))?;
    std::fs::create_dir_all(dir.join("sessions")).map_err(|error| format!("{}: {error}", dir.display()))?;
    let quote = |value: &str| toml::Value::String(value.to_string()).to_string();
    let text = format!(
        "name = {}\nkind = {}\nrepo = {}\n",
        quote(&project.name),
        quote(project.kind.as_str()),
        quote(&files.to_string_lossy())
    );
    crate::write_atomic(&dir.join("project.toml"), text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(dir)
}

/// Adds `folder` as a project where it is: code when it is a git repository's top folder.
fn add_folder(company: &Path, folder: &Path) -> Result<(), String> {
    use crate::project::{NewProject, ProjectKind, Source};
    let top = crate::git::top_level(folder).and_then(|top| top.real_path().ok());
    let kind = if top.is_some() && top == folder.real_path().ok() { ProjectKind::Code } else { ProjectKind::Folder };
    let path = crate::project::check_existing(company, folder, kind)?;
    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| "project".into());
    let new = NewProject { name, kind, source: Source::Existing(path), lead: None, trust_hooks: false };
    crate::project::create_project(company, &new, &mut |_| {}).map(|_| ())
}

/// The files a project can be shared by: a code project's repository, or a folder project's own
/// folder outside Loomfox. A folder project kept inside Loomfox can't be shared.
pub fn shared_files(project: &crate::Project) -> Option<PathBuf> {
    project.repo().or_else(|| project.external.clone().filter(|dir| dir.is_dir()))
}

/// The most hires and tasks a kickoff files.
pub const KICKOFF_MAX: usize = 3;

/// What the CEO drafted for a new company: people to hire and the first tasks, each waiting for
/// your approval.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kickoff {
    pub hires: Vec<KickoffHire>,
    pub tasks: Vec<KickoffTask>,
    /// The problem statement the CEO drafted, if it gave one.
    pub problem: Option<crate::problem::Problem>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct KickoffHire {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct KickoffTask {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub why: String,
    /// The hire (by name) or role it is for.
    #[serde(default)]
    pub who: String,
}

#[derive(serde::Deserialize)]
struct RawKickoff {
    #[serde(default)]
    hires: Vec<KickoffHire>,
    #[serde(default)]
    tasks: Vec<KickoffTask>,
    #[serde(default)]
    problem: RawProblem,
}

#[derive(Default, serde::Deserialize)]
struct RawProblem {
    #[serde(default)]
    goal: String,
    #[serde(default)]
    in_scope: String,
    #[serde(default)]
    out_of_scope: String,
    #[serde(default)]
    done: String,
}

/// The CEO's one question after a company is made: the team and first tasks for its goal.
pub fn kickoff_prompt(company: &str, goal: &str, taken: &[String]) -> String {
    let goal: String = goal.trim().chars().take(1_000).collect();
    let taken = if taken.is_empty() { String::new() } else { format!("\nNames already taken: {}.\n", taken.join(", ")) };
    format!(
        "You are the CEO of {company}, a new company of AI bots. Its goal:\n<goal>\n{goal}\n</goal>\n{taken}\n\
         Propose the first team (at most {KICKOFF_MAX} bots, each a first name and a role) and the first tasks \
         (at most {KICKOFF_MAX}, each one line, small enough for one bot), with a short problem statement: \
         the goal in your words, what is in scope, what is out of scope and what done looks like (one line \
         each). The user approves each before anything happens. Reply with JSON only:\n\
         {{\"problem\": {{\"goal\": \"…\", \"in_scope\": \"…\", \"out_of_scope\": \"…\", \"done\": \"…\"}}, \
         \"hires\": [{{\"name\": \"…\", \"role\": \"…\", \"why\": \"one sentence\"}}], \
         \"tasks\": [{{\"title\": \"…\", \"who\": \"a hire's name\", \"why\": \"one sentence\"}}]}}"
    )
}

/// The longest a kickoff task's title gets, in characters; longer ones end at a word with "…".
const TITLE_MAX: usize = 300;

/// `text` if it has at most `max` characters, else cut at the last whole word that fits, with
/// "…" (counted in `max`). A first word longer than `max` is cut where it must be.
pub fn clip_words(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let room: String = text.chars().take(max.saturating_sub(1)).collect();
    // The cut fell inside a word unless the next character is a space.
    let next_is_space = text.chars().nth(room.chars().count()).is_some_and(char::is_whitespace);
    let kept = if next_is_space { room.as_str() } else { room.rfind(char::is_whitespace).map_or(room.as_str(), |at| &room[..at]) };
    let kept = kept.trim_end_matches(|ch: char| ch.is_whitespace() || ",;:-".contains(ch));
    format!("{}…", if kept.is_empty() { room.as_str() } else { kept })
}

/// Reads the CEO's reply: the first JSON object in it, cut to [`KICKOFF_MAX`] of each, blanks
/// dropped.
pub fn parse_kickoff(reply: &str) -> Result<Kickoff, String> {
    const UNREADABLE: &str = "The reply wasn't a plan. Try again.";
    let start = reply.find('{').ok_or(UNREADABLE)?;
    let end = reply.rfind('}').filter(|end| *end > start).ok_or(UNREADABLE)?;
    let raw: RawKickoff = serde_json::from_str(&reply[start..=end]).map_err(|_| UNREADABLE.to_string())?;
    let line = |text: &str, max: usize| -> String {
        text.lines().next().unwrap_or_default().trim().chars().filter(|ch| !ch.is_control()).take(max).collect()
    };
    let hires: Vec<KickoffHire> = raw
        .hires
        .iter()
        .map(|hire| KickoffHire { name: line(&hire.name, 40), role: line(&hire.role, 60), why: line(&hire.why, 300) })
        .filter(|hire| !hire.name.is_empty())
        .take(KICKOFF_MAX)
        .collect();
    let tasks: Vec<KickoffTask> = raw
        .tasks
        .iter()
        // A title is kept whole: one cut mid-word read as a broken heading in Needs you.
        .map(|task| KickoffTask { title: clip_words(&line(&task.title, usize::MAX), TITLE_MAX), who: line(&task.who, 40), why: line(&task.why, 300) })
        .filter(|task| !task.title.is_empty())
        .take(KICKOFF_MAX)
        .collect();
    if hires.is_empty() && tasks.is_empty() {
        return Err(UNREADABLE.into());
    }
    let mut problem = crate::problem::Problem::default();
    for (ix, part) in [&raw.problem.goal, &raw.problem.in_scope, &raw.problem.out_of_scope, &raw.problem.done].into_iter().enumerate() {
        problem.set_part(ix, &line(part, 300));
    }
    Ok(Kickoff { hires, tasks, problem: (!problem.is_empty()).then_some(problem) })
}

/// Files the kickoff as approvals asked by the CEO `ceo`: each hire as a pending worker with its
/// hire approval, each task as a decision ("Start: …") naming the goal's channel. A hire whose
/// name is taken is skipped. Nothing it files names anything that doesn't exist: hires run on the
/// CEO's own agent with no skills or connectors, and a task's worker is kept only when it is an
/// existing worker or a hire filed here. Its problem statement becomes the company's draft, unless
/// one was already approved. Returns how many were filed.
///
/// The draft itself comes from a one-shot run today; once workers have mailboxes the CEO's wake
/// produces the same [`Kickoff`] and files it here.
pub fn file_kickoff(company: &Path, ceo: &str, kickoff: &Kickoff, channel: Option<&str>, trash: Option<&Path>) -> Result<usize, String> {
    let ceo_toml = company.join("foxes").join(ceo).join("fox.toml");
    let agent = crate::read_toml_str(&ceo_toml, "agent").unwrap_or_default();
    if let Some(problem) = &kickoff.problem
        && !crate::problem::read(company).is_some_and(|old| old.approved)
    {
        crate::problem::write(company, &crate::problem::Problem { lead: ceo.to_string(), approved: false, ..problem.clone() })?;
    }
    let mut filed = 0;
    // (id, name) of each worker a task may name.
    let mut workers: Vec<(String, String)> = crate::subdirs(&company.join("foxes"))
        .into_iter()
        .filter(|(_, dir)| crate::read_toml_str(&dir.join("fox.toml"), "status").as_deref() != Some("pending"))
        .map(|(id, dir)| {
            let name = crate::read_toml_str(&dir.join("fox.toml"), "name").unwrap_or_else(|| id.clone());
            (id, name)
        })
        .collect();
    for hire in &kickoff.hires {
        let new = NewFox {
            name: hire.name.clone(),
            role: hire.role.clone(),
            reports_to: ceo.to_string(),
            agent: agent.clone(),
            soul: crate::fox::soul_starter(&hire.name),
            ..NewFox::default()
        };
        match crate::approval::file_hire(company, &new, &hire.why, None, ceo, None, trash) {
            Ok((_, id)) => {
                filed += 1;
                workers.push((id, hire.name.clone()));
            },
            Err(error) if error.contains("already") => continue,
            Err(error) => return Err(error),
        }
    }
    let ceo_name = crate::read_toml_str(&ceo_toml, "name").unwrap_or_else(|| ceo.to_string());
    // The tasks are one plan: Needs you shows each as a step of it, beside the others.
    // Made unique by the first number it files, so two kickoffs in one second stay apart.
    let next = crate::approval::list(company).last().map_or(1, |last| last.n + 1);
    let plan = format!("kickoff-{}-{next}", crate::time::now_secs());
    for (ix, task) in kickoff.tasks.iter().enumerate() {
        let known = workers.iter().find(|(_, name)| name.eq_ignore_ascii_case(&task.who));
        let who = known.map(|(_, name)| format!(" and gives it to {name}")).unwrap_or_default();
        crate::approval::create(
            company,
            &crate::approval::NewApproval {
                kind: crate::approval::Kind::Decision,
                title: format!("Start: {}", task.title),
                summary: task.why.clone(),
                on_approval: format!("{ceo_name} makes it a task{who}."),
                requested_by: ceo.to_string(),
                channel: channel.filter(|channel| !channel.is_empty()).map(str::to_string),
                plan: Some(plan.clone()),
                step: u32::try_from(ix + 1).ok(),
                assignee: known.map(|(id, _)| id.clone()),
                ..Default::default()
            },
        )?;
        filed += 1;
    }
    Ok(filed)
}

/// `first_channel` from `company.toml`: the channel New company made for the goal.
pub fn first_channel(company: &Path) -> Option<String> {
    crate::read_toml_str(&company.join("company.toml"), "first_channel").filter(|channel| !channel.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn globe() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("globes/me");
        std::fs::create_dir_all(&globe).unwrap();
        (dir, globe)
    }

    #[test]
    fn a_channel_name_comes_from_the_sentence() {
        assert_eq!(channel_name("Launch an online shop for handmade mugs"), "launch-online");
        assert_eq!(channel_name("Ship a new app"), "ship-app");
        assert_eq!(channel_name("  "), "");
        assert_eq!(clean_channel("#Launch Shop!"), "launch-shop");
        assert_eq!(clean_channel("###"), "");
    }

    #[test]
    fn everything_asked_for_is_made_at_once() {
        let (_dir, globe) = globe();
        let new = NewCompany {
            name: "Clayworks".into(),
            icon: Some(ProjectIcon { kind: IconKind::Letters, value: String::new(), color: Some("orange".into()) }),
            goal: "Launch the mug shop".into(),
            channel: "#launch-shop".into(),
            team: Team::Ceo { name: "Reed".into(), agent: "claude".into(), portrait: None },
            monthly_usd: Some(100.0),
            connectors: vec!["github".into()],
            ..NewCompany::default()
        };
        let made = create(&globe, &new).unwrap();
        let toml = std::fs::read_to_string(made.dir.join("company.toml")).unwrap();
        assert!(toml.contains("first_channel = \"launch-shop\""), "{toml}");
        let channel = crate::channel::get(&made.dir, "launch-shop").expect("the first channel is made");
        assert_eq!(channel.goal, crate::goal::list(&made.dir).first().map(|goal| goal.n));
        assert!(toml.contains("monthly_usd = 100"), "{toml}");
        assert!(toml.contains("color = \"orange\""), "{toml}");
        assert_eq!(crate::goal::list(&made.dir)[0].title, "Launch the mug shop");
        assert_eq!(made.goal, Some(1));
        let ceo = made.ceo.unwrap();
        let brief = made.dir.join("foxes").join(&ceo).join("memories").join(BRIEF_FILE);
        assert!(std::fs::read_to_string(brief).unwrap().contains("Launch the mug shop"));
        assert_eq!(crate::worker::connectors(&made.dir)[0].catalog, "github");
    }

    #[test]
    fn a_new_budget_alerts_at_the_usual_share() {
        let (_dir, globe) = globe();
        let new = NewCompany { name: "Northwind".into(), monthly_usd: Some(100.0), ..NewCompany::default() };
        let made = create(&globe, &new).unwrap();
        let budget = crate::usage::budget_settings(&made.dir.join("company.toml")).unwrap();
        assert_eq!((budget.monthly_usd, budget.soft_alert_pct), (100.0, SOFT_ALERT_PCT));
    }

    #[test]
    fn a_copied_alert_share_stays_when_the_amount_is_typed() {
        let (_dir, globe) = globe();
        let from = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        crate::usage::set_company_budget(&from, 250.0, 70).unwrap();
        let new = NewCompany { name: "Harbor".into(), copy_from: Some(from), monthly_usd: Some(300.0), ..NewCompany::default() };
        let made = create(&globe, &new).unwrap();
        let budget = crate::usage::budget_settings(&made.dir.join("company.toml")).unwrap();
        assert_eq!((budget.monthly_usd, budget.soft_alert_pct), (300.0, 70));
    }

    #[test]
    fn a_failure_leaves_nothing_behind() {
        let (_dir, globe) = globe();
        let new = NewCompany { name: "Harbor".into(), connectors: vec!["no-such-connector".into()], ..NewCompany::default() };
        assert!(create(&globe, &new).is_err());
        assert!(crate::subdirs(&globe.join("companies")).is_empty(), "the half-made company was removed");
        assert!(create(&globe, &NewCompany { name: "  ".into(), ..NewCompany::default() }).is_err());
        assert!(crate::subdirs(&globe.join("companies")).is_empty());
    }

    #[test]
    fn copying_brings_settings_but_never_work() {
        let (dir, globe) = globe();
        let from = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        std::fs::create_dir_all(from.join("skills/review")).unwrap();
        std::fs::write(from.join("skills/review/SKILL.md"), "review").unwrap();
        let library = dir.path().join("library/tone");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("SKILL.md"), "tone").unwrap();
        crate::platform::symlink(&library, &from.join("skills/tone")).unwrap();
        crate::usage::set_company_budget(&from, 250.0, 70).unwrap();
        crate::worker::add_connector(&from, crate::worker::Connector::from_entry(crate::worker::entry("slack").unwrap(), false))
            .unwrap();
        crate::goal::create(&from, "Their goal", "").unwrap();
        fox::create_fox(&from, &NewFox { name: "kit".into(), ..NewFox::default() }).unwrap();
        let made = create(&globe, &NewCompany { name: "Harbor".into(), copy_from: Some(from), ..NewCompany::default() })
            .unwrap();
        assert_eq!(std::fs::read_to_string(made.dir.join("skills/review/SKILL.md")).unwrap(), "review");
        assert!(made.dir.join("skills/tone").symlink_metadata().unwrap().file_type().is_symlink(), "a link stays a link");
        assert_eq!(crate::worker::connectors(&made.dir)[0].catalog, "slack");
        let toml = std::fs::read_to_string(made.dir.join("company.toml")).unwrap();
        assert!(toml.contains("monthly_usd = 250") && toml.contains("soft_alert_pct = 70"), "{toml}");
        assert!(crate::goal::list(&made.dir).is_empty(), "no goals");
        assert!(crate::subdirs(&made.dir.join("foxes")).is_empty(), "no workers");
        assert!(crate::subdirs(&made.dir.join("projects")).is_empty(), "no projects");
    }

    #[test]
    fn copying_connectors_never_copies_a_secret_value() {
        let (_dir, globe) = globe();
        let from = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        let mut connector = crate::worker::Connector::from_entry(crate::worker::entry("stripe").unwrap(), true);
        connector.env.insert("STRIPE_SECRET_KEY".into(), "${STRIPE_SECRET_KEY}".into());
        crate::worker::add_connector(&from, connector).unwrap();
        let made = create(&globe, &NewCompany { name: "Harbor".into(), copy_from: Some(from), ..NewCompany::default() })
            .unwrap();
        let copied = crate::worker::connectors(&made.dir);
        assert_eq!(copied[0].env.get("STRIPE_SECRET_KEY").map(String::as_str), Some("${STRIPE_SECRET_KEY}"));
        let mut seen = 0;
        for entry in crate::list_dir(&made.dir) {
            let Ok(text) = std::fs::read_to_string(made.dir.join(&entry.name)) else { continue };
            for line in text.lines().filter(|line| line.contains("STRIPE_SECRET_KEY")) {
                assert!(line.contains("${STRIPE_SECRET_KEY}"), "only a reference is written: {line}");
                assert!(!line.contains("sk_"), "no literal key: {line}");
                seen += 1;
            }
        }
        assert!(seen > 0, "connectors.toml was checked");
    }

    #[test]
    fn a_shared_project_points_at_the_same_files() {
        let (dir, globe) = globe();
        let from = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        let outside = dir.path().join("site");
        std::fs::create_dir_all(&outside).unwrap();
        let source = from.join("projects/site");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("project.toml"),
            format!("name = \"Site\"\nkind = \"folder\"\nrepo = {:?}\n", outside.to_string_lossy()),
        )
        .unwrap();
        let inside = from.join("projects/notes");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("project.toml"), "name = \"Notes\"\nkind = \"folder\"\n").unwrap();
        assert!(shared_files(&crate::Project::open(&inside)).is_none(), "a folder kept in Loomfox isn't shared");
        let made =
            create(&globe, &NewCompany { name: "Harbor".into(), projects: vec![source], ..NewCompany::default() }).unwrap();
        let shared = crate::Project::open(made.dir.join("projects/site"));
        assert_eq!(shared.name, "Site");
        assert_eq!(shared.external.as_deref(), Some(outside.as_path()));
    }

    #[test]
    fn a_shared_repository_lists_only_its_own_task_folders() {
        let (dir, globe) = globe();
        let git = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(cwd).args(args).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let from = crate::project::create_company(&globe, "Kitsune Studio").unwrap();
        let source = from.join("projects/booking");
        let repo = source.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(source.join("project.toml"), "name = \"booking\"\nkind = \"code\"\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        git(&repo, &["worktree", "add", "-q", "-b", "kit-a", source.join("worktrees/kit-a").to_str().unwrap()]);
        let made =
            create(&globe, &NewCompany { name: "Harbor".into(), projects: vec![source.clone()], ..NewCompany::default() }).unwrap();
        let shared = crate::Project::open(made.dir.join("projects/booking"));
        git(&repo, &["worktree", "add", "-q", "-b", "ren-b", shared.path.join("worktrees/ren-b").to_str().unwrap()]);
        let branches = |project: &crate::Project| -> Vec<Option<String>> {
            project.code_worktrees(&[]).unwrap().into_iter().map(|tree| tree.branch).collect()
        };
        assert_eq!(branches(&shared), vec![Some("main".into()), Some("ren-b".into())]);
        assert_eq!(branches(&crate::Project::open(&source)), vec![Some("main".into()), Some("kit-a".into())]);
        drop(dir);
    }

    #[test]
    fn a_kickoff_becomes_approvals_and_nothing_else() {
        let (_dir, globe) = globe();
        let made = create(
            &globe,
            &NewCompany {
                name: "Clayworks".into(),
                goal: "Launch the mug shop".into(),
                channel: "launch-shop".into(),
                team: Team::Ceo { name: "Reed".into(), agent: "claude".into(), portrait: None },
                ..NewCompany::default()
            },
        )
        .unwrap();
        let prompt = kickoff_prompt("Clayworks", "Launch the mug shop", &["Reed".into()]);
        assert!(prompt.contains("Launch the mug shop") && prompt.contains("Reed"), "{prompt}");
        assert!(parse_kickoff("no plan here").is_err());
        assert!(parse_kickoff("{\"hires\": [], \"tasks\": []}").is_err());
        let reply = "Sure.\n{\"hires\": [{\"name\": \"Fern\", \"role\": \"frontend\", \"why\": \"Builds the shop.\"}, \
                     {\"name\": \"Reed\", \"role\": \"twin\"}, {\"name\": \"\"}], \
                     \"tasks\": [{\"title\": \"Pick a shop platform\", \"who\": \"Fern\", \"why\": \"Everything waits on it.\"}]}";
        let kickoff = parse_kickoff(reply).unwrap();
        assert_eq!(kickoff.hires.len(), 2, "the blank name is dropped");
        assert_eq!(kickoff.problem, None, "no problem statement in the reply");
        let ceo = made.ceo.unwrap();
        let filed = file_kickoff(&made.dir, &ceo, &kickoff, first_channel(&made.dir).as_deref(), None).unwrap();
        assert_eq!(crate::problem::read(&made.dir), None);
        assert_eq!(filed, 2, "Reed's name is taken, so that hire is skipped");
        let approvals = crate::approval::list(&made.dir);
        let hire = approvals.iter().find(|item| item.kind == crate::approval::Kind::Hire).unwrap();
        assert_eq!(hire.requested_by, ceo);
        assert_eq!(hire.hire.as_ref().unwrap().reports_to, ceo);
        let task = approvals.iter().find(|item| item.kind == crate::approval::Kind::Decision).unwrap();
        assert_eq!(task.title, "Start: Pick a shop platform");
        assert_eq!(task.channel.as_deref(), Some("launch-shop"));
        assert!(task.on_approval.contains("gives it to Fern"), "{}", task.on_approval);
        assert_eq!((task.step, task.assignee.as_deref()), (Some(1), Some("fern")), "a step of the plan, for Fern");
        assert!(task.plan.is_some());
        assert_eq!(hire.plan, None, "hires aren't steps");
        let stray = Kickoff { tasks: vec![KickoffTask { title: "Write the FAQ".into(), who: "Nobody".into(), why: String::new() }], ..Kickoff::default() };
        file_kickoff(&made.dir, &ceo, &stray, None, None).unwrap();
        let faq = crate::approval::list(&made.dir).into_iter().find(|item| item.title == "Start: Write the FAQ").unwrap();
        assert!(!faq.on_approval.contains("Nobody"), "a worker that doesn't exist isn't named: {}", faq.on_approval);
        assert_eq!(faq.assignee, None, "nor given the work");
        assert_ne!(faq.plan, task.plan, "another kickoff is another plan");
        let fern = crate::subdirs(&made.dir.join("foxes")).into_iter().find(|(id, _)| id == "fern").unwrap().1;
        assert!(std::fs::read_to_string(fern.join("fox.toml")).unwrap().contains("pending"), "Fern waits for approval");
        let agent = crate::read_toml_str(&made.dir.join("foxes").join(&ceo).join("fox.toml"), "agent").unwrap_or_default();
        assert_eq!(crate::read_toml_str(&fern.join("fox.toml"), "agent").unwrap_or_default(), agent, "hires run on the CEO's agent");
        assert!(crate::subdirs(&made.dir.join("projects")).is_empty(), "no task was started");
    }

    #[test]
    fn a_long_task_title_is_kept_whole_or_cut_at_a_word() {
        // The real title that came back cut at 120 characters, as "…and a proposed fi".
        let title = "Reproduce the top-ranked issue from Mira’s list locally and write a short note covering the root cause and a proposed fix";
        let reply = format!("{{\"tasks\": [{{\"title\": \"{title}\", \"who\": \"Theo\"}}]}}");
        assert_eq!(parse_kickoff(&reply).unwrap().tasks[0].title, title);
        let long = "word ".repeat(100);
        let reply = format!("{{\"tasks\": [{{\"title\": \"{long}\"}}]}}");
        let cut = parse_kickoff(&reply).unwrap().tasks[0].title.clone();
        assert!(cut.chars().count() <= TITLE_MAX && cut.ends_with("word…"), "{cut}");
        assert_eq!(clip_words("a proposed fix", 13), "a proposed…");
        assert_eq!(clip_words("a proposed fix", 14), "a proposed fix");
        assert_eq!(clip_words("abcdefghij", 5), "abcd…", "one long word is cut where it must be");
    }

    #[test]
    fn a_kickoff_drafts_the_problem_statement() {
        let (_dir, globe) = globe();
        let made = create(
            &globe,
            &NewCompany {
                name: "Clayworks".into(),
                goal: "Launch the mug shop".into(),
                team: Team::Ceo { name: "Reed".into(), agent: "claude".into(), portrait: None },
                ..NewCompany::default()
            },
        )
        .unwrap();
        let prompt = kickoff_prompt("Clayworks", "Launch the mug shop", &[]);
        assert!(prompt.contains("\"out_of_scope\"") && prompt.contains("what done looks like"), "{prompt}");
        let reply = "{\"problem\": {\"goal\": \"Sell mugs online\\nsecond line\", \"in_scope\": \"Shop, photos\", \
                     \"out_of_scope\": \"Wholesale\", \"done\": \"First order paid\"}, \
                     \"hires\": [{\"name\": \"Fern\", \"role\": \"frontend\"}]}";
        let kickoff = parse_kickoff(reply).unwrap();
        let problem = kickoff.problem.clone().unwrap();
        assert_eq!(problem.goal, "Sell mugs online", "one line each");
        assert_eq!(problem.out_of_scope, "Wholesale");
        let ceo = made.ceo.unwrap();
        file_kickoff(&made.dir, &ceo, &kickoff, None, None).unwrap();
        let draft = crate::problem::read(&made.dir).unwrap();
        assert_eq!((draft.lead.as_str(), draft.approved, draft.done.as_str()), (ceo.as_str(), false, "First order paid"));
        crate::problem::approve(&made.dir).unwrap();
        let again = Kickoff { problem: Some(crate::problem::Problem { goal: "Something else".into(), ..Default::default() }), ..Kickoff::default() };
        file_kickoff(&made.dir, &ceo, &again, None, None).unwrap();
        assert_eq!(crate::problem::read(&made.dir).unwrap().goal, "Sell mugs online", "an approved statement is kept");
    }
}
