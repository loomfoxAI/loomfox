//! Creating projects and companies.
//!
//! A project's id is its folder name under `projects/`: derived from its display name when it
//! is made ([`crate::fox::slug_or`], deduped like fox ids) and never changed. A code project's
//! repository is `repo/` (made with `git init` or `git clone`), or an existing folder named by
//! `repo = "/abs/path"` in `project.toml`, used where it is rather than copied.

use crate::platform::RealPath;
use std::path::{Path, PathBuf};

use crate::fox::{self, unique_id, validate_name};
use crate::{Project, git, subdirs};

/// What a project holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProjectKind {
    /// A git repository: work happens in task folders on their own branches.
    #[default]
    Code,
    /// Plain files: tasks run in the folder itself.
    Folder,
}

impl ProjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Folder => "folder",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "code" => Ok(Self::Code),
            "folder" => Ok(Self::Folder),
            other => Err(format!("A project is code or folder, not {other}.")),
        }
    }
}

/// Where a new project's files come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Code: a new repository in `repo/` with a README and a first commit.
    Init,
    /// Code: `git clone` of this URL into `repo/`.
    Clone(String),
    /// An existing folder, used where it is (a git repository's top folder for code).
    Existing(PathBuf),
    /// Folder: an empty project folder.
    Empty,
}

/// What a new project needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewProject {
    /// The display name; the id comes from it.
    pub name: String,
    pub kind: ProjectKind,
    pub source: Source,
    /// A fox id.
    pub lead: Option<String>,
    /// For a clone or an existing git folder: the user chose to let the repository's own hooks
    /// and filters run (`git::trust`). A new repository is Loomfox's own and always trusted.
    pub trust_hooks: bool,
}

/// The folder of project `id` in `company`: a plain folder (not a symlink) directly inside the
/// company's `projects/`, so ids from the command line or a cloned company can't reach out.
pub fn project_dir(company: &Path, id: &str) -> Result<PathBuf, String> {
    let refuse = || format!("There is no project {id} in this company.");
    if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
        return Err(refuse());
    }
    let projects = company.join("projects");
    let dir = projects.join(id);
    let meta = std::fs::symlink_metadata(&dir).map_err(|_| refuse())?;
    if !meta.file_type().is_dir() {
        return Err(refuse());
    }
    let projects = projects.real_path().map_err(|error| format!("{}: {error}", projects.display()))?;
    let canonical = dir.real_path().map_err(|error| format!("{}: {error}", dir.display()))?;
    if canonical.parent() != Some(projects.as_path()) {
        return Err(refuse());
    }
    Ok(canonical)
}

/// `globes/{account}/companies/{company}` → the Loomfox root, when the company sits in one.
pub(crate) fn loomfox_root(company: &Path) -> Option<PathBuf> {
    let root = company.parent()?.parent()?.parent()?.parent()?;
    root.join("globes").is_dir().then(|| root.real_path().ok()).flatten()
}

/// Checks an existing folder for a project and returns it canonical: a folder, not inside the
/// Loomfox folder (another project's files) and not containing it, and for code the top folder
/// of a git repository.
pub fn check_existing(company: &Path, path: &Path, kind: ProjectKind) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("Choose the folder by its full path.".into());
    }
    let canonical = path.real_path().map_err(|_| format!("{} isn't a folder.", path.display()))?;
    if !canonical.is_dir() {
        return Err(format!("{} isn't a folder.", path.display()));
    }
    let root = loomfox_root(company).unwrap_or_else(|| company.real_path().unwrap_or(company.to_path_buf()));
    if canonical.starts_with(&root) {
        return Err("That folder is inside your Loomfox folder. Choose a folder of your own.".into());
    }
    if root.starts_with(&canonical) {
        return Err("That folder holds your Loomfox folder. Choose the project's own folder.".into());
    }
    if kind == ProjectKind::Code {
        match git::top_level(&canonical).and_then(|top| top.real_path().ok()) {
            Some(top) if top == canonical => {},
            Some(top) => {
                return Err(format!(
                    "That folder is inside the repository at {}. Choose its top folder.",
                    top.display()
                ));
            },
            None => return Err("That folder isn't a git repository. Make it a folder project instead.".into()),
        }
    }
    Ok(canonical)
}

/// The `project.toml` text.
fn project_toml(name: &str, kind: ProjectKind, lead: Option<&str>, external: Option<&Path>) -> String {
    let quote = |value: &str| toml::Value::String(value.to_string()).to_string();
    let mut text = format!("name = {}\nkind = {}\n", quote(name), quote(kind.as_str()));
    if let Some(lead) = lead.filter(|lead| !lead.is_empty()) {
        text.push_str(&format!("lead = {}\n", quote(lead)));
    }
    if let Some(external) = external {
        text.push_str(&format!("repo = {}\n", quote(&external.to_string_lossy())));
    }
    text
}

/// Makes `projects/{id}/` with `project.toml`, `tasks/` and `sessions/`, and its files from
/// `new.source`. Clone progress lines go to `progress`. If a step fails, the half-made project
/// folder is removed and nothing else changed.
pub fn create_project(company: &Path, new: &NewProject, progress: &mut dyn FnMut(&str)) -> Result<Project, String> {
    create_project_until(company, new, progress, &std::sync::atomic::AtomicBool::new(false))
}

/// [`create_project`] whose clone ends when `stop` is set ([`git::clone_repo_until`]); the
/// half-made project folder is removed then too.
pub fn create_project_until(
    company: &Path,
    new: &NewProject,
    progress: &mut dyn FnMut(&str),
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Project, String> {
    let projects = company.join("projects");
    let existing: Vec<(String, PathBuf)> = subdirs(&projects);
    // Every folder keeps its id taken; removed projects free their name and folder.
    let ids: Vec<String> = existing.iter().map(|(id, _)| id.clone()).collect();
    let listed: Vec<Project> =
        existing.iter().map(|(_, path)| Project::open(path.clone())).filter(|project| !project.removed).collect();
    let names: Vec<String> = listed.iter().map(|project| project.name.clone()).collect();
    let kind = match new.source {
        Source::Init | Source::Clone(_) => ProjectKind::Code,
        Source::Empty => ProjectKind::Folder,
        Source::Existing(_) => new.kind,
    };
    let external = match &new.source {
        Source::Existing(path) => Some(check_existing(company, path, kind)?),
        _ => None,
    };
    if let Some(external) = &external
        && let Some(taken) = listed.iter().find(|project| {
            project.external.as_ref().and_then(|path| path.real_path().ok()).as_ref() == Some(external)
        })
    {
        return Err(format!("{} is already the project {}.", external.display(), taken.name));
    }
    let name = fox::validate_display_name(&new.name, &names)
        .map_err(|error| error.replace("a bot called", "a project called"))?;
    let id = unique_id(&fox::slug_or(&name, "project"), &ids);
    validate_name(&id, &ids)?;
    std::fs::create_dir_all(&projects).map_err(|error| format!("{}: {error}", projects.display()))?;
    let dir = projects.join(&id);
    std::fs::create_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let made = (|| {
        for sub in ["tasks", "sessions"] {
            std::fs::create_dir(dir.join(sub)).map_err(|error| error.to_string())?;
        }
        // `project.toml` first: next to it, `repo/` is a repository Loomfox made (git::trusted).
        crate::write_atomic(
            &dir.join("project.toml"),
            project_toml(&name, kind, new.lead.as_deref(), external.as_deref()).as_bytes(),
        )
        .map_err(|error| error.to_string())?;
        match &new.source {
            Source::Init => git::init_repo(&dir.join("repo"), &name),
            Source::Clone(url) => {
                git::clone_repo_until(url, &dir.join("repo"), progress, stop)?;
                if new.trust_hooks { git::trust(&dir.join("repo")).map(|_| ()) } else { Ok(()) }
            },
            Source::Existing(_) | Source::Empty => Ok(()),
        }
    })();
    // An existing repository is the user's: trusted only when they said so. Its folder isn't
    // removed on failure, so this comes after the project folder is made.
    if made.is_ok()
        && new.trust_hooks
        && kind == ProjectKind::Code
        && let Some(external) = &external
        && let Err(error) = git::trust(external)
    {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(error);
    }
    match made {
        Ok(()) => Ok(Project::open(dir)),
        Err(error) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(error)
        },
    }
}

/// The projects `company` lists (not removed), hidden ones too.
pub fn listed(company: &Path) -> Vec<Project> {
    subdirs(&company.join("projects")).into_iter().map(|(_, path)| Project::open(path)).filter(|project| !project.removed).collect()
}

/// The project already linked to `folder` (compared by real path), hidden or not.
pub fn linked_to(company: &Path, folder: &Path) -> Option<Project> {
    let folder = folder.real_path().ok()?;
    listed(company)
        .into_iter()
        .find(|project| project.external.as_ref().and_then(|path| path.real_path().ok()).as_ref() == Some(&folder))
}

/// The name a project from `base` (a folder's or a repository's name) gets: `base`, else
/// "`base` 2", "`base` 3"… the first no listed project has as its name (ignoring case) or id.
pub fn free_name(base: &str, projects: &[Project]) -> String {
    let taken = |name: &str| {
        let id = fox::slug_or(name, "project");
        projects.iter().any(|project| project.name.eq_ignore_ascii_case(name) || project.id == id)
    };
    (1..).map(|n| if n == 1 { base.to_string() } else { format!("{base} {n}") }).find(|name| !taken(name)).unwrap_or_default()
}

/// The project a new task goes in: the first shown code project, else the first shown one.
/// A company with none gets one first, named after it (`name`): a new repository, or an empty
/// folder where git can't make one. A task never waits for someone to add a project.
pub fn for_task(company: &Path, name: &str) -> Result<Project, String> {
    let projects = listed(company);
    let shown = || projects.iter().filter(|project| !project.hidden);
    if let Some(project) = shown().find(|project| project.kind == ProjectKind::Code).or_else(|| shown().next()) {
        return Ok(project.clone());
    }
    let name = free_name(if name.trim().is_empty() { "Workspace" } else { name.trim() }, &projects);
    let new = |kind, source| NewProject { name: name.clone(), kind, source, lead: None, trust_hooks: false };
    create_project(company, &new(ProjectKind::Code, Source::Init), &mut |_| {})
        .or_else(|_| create_project(company, &new(ProjectKind::Folder, Source::Empty), &mut |_| {}))
}

/// The folder id a new project called `name` gets in `company`: `projects/{id}`.
pub fn next_id(company: &Path, name: &str) -> String {
    let ids: Vec<String> = subdirs(&company.join("projects")).into_iter().map(|(id, _)| id).collect();
    unique_id(&fox::slug_or(name, "project"), &ids)
}

/// Undoes adding project `id` right after it was added: only Loomfox's entry goes, never the
/// files of a folder of the user's own. A linked folder's entry with no tasks or sessions yet
/// (`projects/{id}/` holds only Loomfox's own files) is deleted, so the id is free again;
/// otherwise it is taken out as [`remove`] does without a Trash.
pub fn undo_add(company: &Path, id: &str) -> Result<(), String> {
    let project = listed_project(company, id)?;
    let _ = crate::land::record(&project, None);
    let empty = |sub: &str| {
        std::fs::read_dir(project.path.join(sub)).map_or(true, |mut entries| {
            entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == ".DS_Store"))
        })
    };
    let only_ours = std::fs::read_dir(&project.path).is_ok_and(|entries| {
        entries.filter_map(|entry| entry.ok()).all(|entry| {
            ["project.toml", "tasks", "sessions", ".DS_Store"].contains(&entry.file_name().to_string_lossy().as_ref())
        })
    });
    if project.external.is_some() && only_ours && empty("tasks") && empty("sessions") {
        return std::fs::remove_dir_all(&project.path).map_err(|error| format!("{}: {error}", project.path.display()));
    }
    remove(company, id, None).map(|_| ())
}

/// The project `id` in `company`, unless it was removed.
fn listed_project(company: &Path, id: &str) -> Result<Project, String> {
    let project = Project::open(project_dir(company, id)?);
    if project.removed {
        return Err(format!("There is no project {id} in this company."));
    }
    Ok(project)
}

/// Sets project `id`'s display name. Its id, folder, branches and sessions don't change, so it
/// is safe while its agents run. Names are unique in the company, ignoring case.
pub fn set_name(company: &Path, id: &str, name: &str) -> Result<Project, String> {
    let project = listed_project(company, id)?;
    let others: Vec<String> = subdirs(&company.join("projects"))
        .into_iter()
        .map(|(_, path)| Project::open(path))
        .filter(|other| !other.removed && other.id != project.id)
        .map(|other| other.name)
        .collect();
    let name = fox::validate_display_name(name, &others)
        .map_err(|error| error.replace("a bot called", "a project called"))?;
    fox::set_top_level(&project.path.join("project.toml"), "name", &name)?;
    Ok(Project::open(project.path))
}

/// Sets the editor project `id` opens in (an app's name, such as "Zed").
pub fn set_editor(company: &Path, id: &str, editor: &str) -> Result<Project, String> {
    let project = listed_project(company, id)?;
    fox::set_top_level(&project.path.join("project.toml"), "editor", editor.trim())?;
    Ok(Project::open(project.path))
}

/// Sets project `id`'s lead (a bot id), or clears it (None: the company's lead answers).
pub fn set_lead(company: &Path, id: &str, lead: Option<&str>) -> Result<Project, String> {
    let project = listed_project(company, id)?;
    let file = project.path.join("project.toml");
    match lead.map(str::trim).filter(|lead| !lead.is_empty()) {
        Some(lead) => fox::set_top_level(&file, "lead", lead)?,
        None => fox::remove_top_level(&file, "lead")?,
    }
    Ok(Project::open(project.path))
}

/// Hides project `id` from the sidebar, or shows it again.
pub fn set_hidden(company: &Path, id: &str, hidden: bool) -> Result<Project, String> {
    let project = listed_project(company, id)?;
    fox::set_top_level_value(&project.path.join("project.toml"), "hidden", toml::Value::Boolean(hidden))?;
    Ok(Project::open(project.path))
}

/// Turns Land on main when approved on or off for project `id` (`land_on_main = true` in its
/// `project.toml`; off removes the key, so the file reads as it did before).
pub fn set_land_on_main(company: &Path, id: &str, on: bool) -> Result<Project, String> {
    let project = listed_project(company, id)?;
    let file = project.path.join("project.toml");
    if on {
        let repo = project.repo().ok_or("Only a project with a git repository can land on main.")?;
        let target = crate::land::default_target(&repo).ok_or("Loomfox can't tell which branch is this repository's main.")?;
        // Your choice goes in Loomfox's own state first: project.toml alone (which a bot can
        // write) never turns it on.
        crate::land::record(&project, Some(&target))?;
        fox::set_top_level_value(&file, "land_on_main", toml::Value::Boolean(true))?;
    } else {
        crate::land::record(&project, None)?;
        fox::remove_top_level(&file, "land_on_main")?;
    }
    Ok(Project::open(project.path))
}

/// How a project is drawn in the sidebar and tabs, kept in its `project.toml` as
/// `icon = { kind = "letters", value = "RR", color = "green" }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectIcon {
    pub kind: IconKind,
    /// The letters (two at most), the emoji, the icon's name, or for an avatar its image file.
    pub value: String,
    /// A named swatch, `#rrggbb`, or None for the colour taken from the name.
    pub color: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconKind {
    Letters,
    Avatar,
    Icon,
    Emoji,
}

impl IconKind {
    pub const ALL: [IconKind; 4] = [IconKind::Letters, IconKind::Avatar, IconKind::Icon, IconKind::Emoji];

    pub fn key(self) -> &'static str {
        match self {
            IconKind::Letters => "letters",
            IconKind::Avatar => "avatar",
            IconKind::Icon => "icon",
            IconKind::Emoji => "emoji",
        }
    }
}

impl ProjectIcon {
    pub fn from_toml(value: &toml::Value) -> Option<Self> {
        let table = value.as_table()?;
        let text = |key: &str| table.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
        let kind = IconKind::ALL.into_iter().find(|kind| Some(kind.key()) == text("kind"))?;
        let value = text("value").unwrap_or_default().to_string();
        if value.is_empty() && kind != IconKind::Letters {
            return None;
        }
        Some(ProjectIcon { kind, value, color: text("color").map(str::to_string) })
    }

    pub(crate) fn to_toml(&self) -> toml::Value {
        let mut table = toml::Table::new();
        table.insert("kind".into(), toml::Value::String(self.kind.key().into()));
        table.insert("value".into(), toml::Value::String(self.value.clone()));
        if let Some(color) = &self.color {
            table.insert("color".into(), toml::Value::String(color.clone()));
        }
        toml::Value::Table(table)
    }
}

/// Letters for a name: the first letters of its first two words ("rate-rust-migration" → "RR"),
/// else its first two letters.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let letters: String = match words.as_slice() {
        [] => String::new(),
        [one] => one.chars().take(2).collect(),
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

/// Sets project `id`'s icon; None goes back to its initials in its name's colour. An avatar's
/// image is copied into the project folder (`icon.{ext}`), so moving the original keeps it.
pub fn set_icon(company: &Path, id: &str, icon: Option<&ProjectIcon>) -> Result<Project, String> {
    let project = listed_project(company, id)?;
    let file = project.path.join("project.toml");
    match icon {
        None => fox::remove_top_level(&file, "icon")?,
        Some(icon) => {
            let mut icon = icon.clone();
            if icon.kind == IconKind::Avatar {
                let source = PathBuf::from(&icon.value);
                if source.parent() != Some(project.path.as_path()) {
                    let ext = source.extension().and_then(|ext| ext.to_str()).unwrap_or("png").to_lowercase();
                    let copy = project.path.join(format!("icon.{ext}"));
                    std::fs::copy(&source, &copy).map_err(|error| format!("{}: {error}", source.display()))?;
                    icon.value = copy.to_string_lossy().to_string();
                }
            }
            if icon.kind == IconKind::Letters {
                icon.value = icon.value.trim().chars().take(2).collect::<String>().to_uppercase();
            }
            fox::set_top_level_value(&file, "icon", icon.to_toml())?;
        },
    }
    Ok(Project::open(project.path))
}

/// What [`remove`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removed {
    /// `removed = true` in `project.toml`: nothing lists it, its files stay where they are.
    Dropped(Project),
    /// Its Loomfox folder (`projects/{id}/`, with `repo/` and task folders) was moved here.
    Trashed(Project, PathBuf),
}

/// Takes project `id` out of Loomfox. Without `trash` only the entry goes: a flag in its
/// `project.toml`, so its task folders (git worktrees with absolute links) keep working and
/// adding the folder again works. With `trash` (a Trash folder) a project Loomfox made has its
/// folder moved there; a project on a folder of the user's own never has that folder moved.
pub fn remove(company: &Path, id: &str, trash: Option<&Path>) -> Result<Removed, String> {
    let project = listed_project(company, id)?;
    // Your land-on-main choice goes with it: a project added there later starts off.
    let _ = crate::land::record(&project, None);
    let Some(trash) = trash else {
        fox::set_top_level_value(&project.path.join("project.toml"), "removed", toml::Value::Boolean(true))?;
        return Ok(Removed::Dropped(Project::open(project.path)));
    };
    if project.external.is_some() {
        return Err(format!(
            "{} is your own folder; Loomfox never moves it. Remove the project without moving files to the Trash.",
            project.external.as_deref().unwrap_or(&project.path).display()
        ));
    }
    std::fs::create_dir_all(trash).map_err(|error| format!("{}: {error}", trash.display()))?;
    let taken: Vec<String> = std::fs::read_dir(trash)
        .map(|entries| {
            entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into()).collect()
        })
        .unwrap_or_default();
    let target = trash.join(unique_id(&project.id, &taken));
    std::fs::rename(&project.path, &target)
        .map_err(|error| format!("Could not move {} to the Trash: {error}", project.path.display()))?;
    Ok(Removed::Trashed(project, target))
}

/// The Trash folder: `LOOMFOX_TRASH_DIR` if set (tests), else `~/.Trash`.
pub fn trash_dir() -> Option<PathBuf> {
    std::env::var_os("LOOMFOX_TRASH_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(|| {
        crate::platform::home().filter(|home| !home.is_empty()).map(|home| PathBuf::from(home).join(".Trash"))
    })
}

/// Makes `companies/{id}/` in `globe` with `company.toml`, `foxes/`, `skills/`, `memories/` and an
/// empty `projects/`. Returns its folder.
pub fn create_company(globe: &Path, name: &str) -> Result<PathBuf, String> {
    let companies = globe.join("companies");
    let existing = subdirs(&companies);
    let ids: Vec<String> = existing.iter().map(|(id, _)| id.clone()).collect();
    let names: Vec<String> = existing
        .iter()
        .map(|(id, path)| crate::read_toml_str(&path.join("company.toml"), "name").unwrap_or_else(|| id.clone()))
        .collect();
    let name = fox::validate_display_name(name, &names)
        .map_err(|error| error.replace("a bot called", "a company called"))?;
    let id = unique_id(&fox::slug_or(&name, "company").replace('-', "_"), &ids);
    std::fs::create_dir_all(&companies).map_err(|error| error.to_string())?;
    let dir = companies.join(&id);
    std::fs::create_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for sub in ["foxes", "skills", "memories", "projects"] {
        std::fs::create_dir_all(dir.join(sub)).map_err(|error| error.to_string())?;
    }
    let quote = |value: &str| toml::Value::String(value.to_string()).to_string();
    crate::write_atomic(&dir.join("company.toml"), format!("name = {}\n", quote(&name)).as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(dir)
}

/// Renames the company at `dir` (its `company.toml` name; the folder keeps its id). Refuses a
/// name another company in the same globe has.
pub fn rename_company(dir: &Path, name: &str) -> Result<(), String> {
    let companies = dir.parent().ok_or("That company has no globe.")?;
    let others: Vec<String> = subdirs(companies)
        .into_iter()
        .filter(|(_, path)| path != dir)
        .map(|(id, path)| crate::read_toml_str(&path.join("company.toml"), "name").unwrap_or(id))
        .collect();
    let name = fox::validate_display_name(name, &others)
        .map_err(|error| error.replace("a bot called", "a company called"))?;
    fox::set_top_level(&dir.join("company.toml"), "name", &name)
}

/// The `projects/discovery` folder project older versions made in every company: moved to
/// `trash` when it is exactly as made (its `project.toml`, empty `tasks/` and `sessions/`),
/// else left as an ordinary project the user can remove. Returns where it went, if it moved.
pub fn retire_discovery(company: &Path, trash: &Path) -> Result<Option<PathBuf>, String> {
    let dir = company.join("projects/discovery");
    if !discovery_untouched(&dir) {
        return Ok(None);
    }
    std::fs::create_dir_all(trash).map_err(|error| error.to_string())?;
    let taken: Vec<String> = std::fs::read_dir(trash)
        .map(|entries| {
            entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into()).collect()
        })
        .unwrap_or_default();
    let target = trash.join(unique_id("discovery", &taken));
    std::fs::rename(&dir, &target)
        .map_err(|error| format!("Could not move {} to the Trash: {error}", dir.display()))?;
    Ok(Some(target))
}

fn discovery_untouched(dir: &Path) -> bool {
    let is_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let empty = |path: &Path| {
        std::fs::read_dir(path)
            .is_ok_and(|mut entries| entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == ".DS_Store")))
    };
    // As made: name "Discovery", kind "folder", nothing else.
    let made = crate::read_regular(&dir.join("project.toml"))
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|table| {
            table.len() == 2
                && table.get("name").and_then(|v| v.as_str()) == Some("Discovery")
                && table.get("kind").and_then(|v| v.as_str()) == Some(ProjectKind::Folder.as_str())
        });
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    let names: Vec<String> =
        entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into()).collect();
    names.iter().all(|name| ["project.toml", "tasks", "sessions", ".DS_Store"].contains(&name.as_str()))
        && std::fs::symlink_metadata(dir.join("project.toml")).is_ok_and(|meta| meta.is_file())
        && made
        && ["tasks", "sessions"]
            .iter()
            .all(|sub| !dir.join(sub).exists() || (is_dir(&dir.join(sub)) && empty(&dir.join(sub))))
}

#[cfg(test)]
pub(crate) mod tests {

    #[test]
    fn initials_take_two_words_or_two_letters() {
        assert_eq!(initials("rate-rust-migration"), "RR");
        assert_eq!(initials("hyuskui"), "HY");
        assert_eq!(initials("Reports dashboard"), "RD");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn an_icon_is_kept_in_project_toml_and_reset_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let site = create_project(
            company,
            &NewProject { name: "Site".into(), kind: ProjectKind::Folder, source: Source::Empty, lead: None, trust_hooks: false },
            &mut |_| {},
        )
        .unwrap();
        let letters = ProjectIcon { kind: IconKind::Letters, value: "lo".into(), color: Some("violet".into()) };
        let set = set_icon(company, &site.id, Some(&letters)).unwrap();
        assert_eq!(set.icon, Some(ProjectIcon { value: "LO".into(), ..letters }));
        assert_eq!(set.name, "Site", "the other keys stay");
        let picture = dir.path().join("me.png");
        std::fs::write(&picture, b"png").unwrap();
        let avatar = ProjectIcon { kind: IconKind::Avatar, value: picture.to_string_lossy().into(), color: None };
        let set = set_icon(company, &site.id, Some(&avatar)).unwrap();
        let kept = PathBuf::from(&set.icon.unwrap().value);
        assert_eq!(kept.file_name().unwrap(), "icon.png");
        assert_eq!(kept.parent().unwrap().file_name(), site.path.file_name());
        assert!(kept.is_file());
        assert_eq!(set_icon(company, &site.id, None).unwrap().icon, None);
    }

    #[test]
    fn land_on_main_is_off_by_default_kept_in_project_toml_and_off_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path();
        let folder = create_project(
            company,
            &NewProject { name: "Notes".into(), kind: ProjectKind::Folder, source: Source::Empty, lead: None, trust_hooks: false },
            &mut |_| {},
        )
        .unwrap();
        assert!(set_land_on_main(company, &folder.id, true).unwrap_err().contains("git repository"), "a folder has no main");
        let site = create_project(
            company,
            &NewProject { name: "Site".into(), kind: ProjectKind::Code, source: Source::Init, lead: None, trust_hooks: false },
            &mut |_| {},
        )
        .unwrap();
        let file = site.path.join("project.toml");
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(!site.land_on_main && crate::land::turned_on(&site).is_none(), "off for every project until you turn it on");
        let on = set_land_on_main(company, &site.id, true).unwrap();
        assert!(on.land_on_main && Project::open(&site.path).land_on_main);
        assert!(std::fs::read_to_string(&file).unwrap().contains("land_on_main = true"));
        let target = crate::land::default_target(&on.repo().unwrap());
        assert!(target.is_some() && crate::land::turned_on(&on) == target, "and recorded in Loomfox's state, with its branch");
        assert_eq!(on.name, "Site", "the other keys stay");
        let off = set_land_on_main(company, &site.id, false).unwrap();
        assert!(!off.land_on_main && crate::land::turned_on(&off).is_none());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "off reads as the file did before");
        assert!(set_land_on_main(company, "nope", true).is_err());
    }

    #[test]
    fn a_task_in_a_company_with_no_project_gets_one_made() {
        let (_dir, company) = company();
        let made = for_task(&company, "Sellie").unwrap();
        assert_eq!((made.name.as_str(), made.kind), ("Sellie", ProjectKind::Code));
        assert!(made.repo().is_some_and(|repo| repo.join("README.md").is_file()), "a new repository for worktrees");
        assert_eq!(for_task(&company, "Sellie").unwrap().id, made.id, "made once, then used");
        let task = crate::task::create(&made, &crate::task::NewTask { title: "Ship an app".into(), ..Default::default() }).unwrap();
        assert!(task.dir.starts_with(&made.path));
        assert_eq!(listed(&company).len(), 1);
    }

    #[test]
    fn a_task_uses_a_shown_project_and_never_a_hidden_one() {
        let (_dir, company) = company();
        let folder = |name: &str| NewProject { name: name.into(), kind: ProjectKind::Folder, source: Source::Empty, lead: None, trust_hooks: false };
        let notes = create_project(&company, &folder("Notes"), &mut |_| {}).unwrap();
        assert_eq!(for_task(&company, "Sellie").unwrap().id, notes.id, "an existing project is used");
        let code = NewProject { name: "Site".into(), kind: ProjectKind::Code, source: Source::Init, lead: None, trust_hooks: false };
        let site = create_project(&company, &code, &mut |_| {}).unwrap();
        assert_eq!(for_task(&company, "Sellie").unwrap().id, site.id, "a code project first");
        set_hidden(&company, &site.id, true).unwrap();
        set_hidden(&company, &notes.id, true).unwrap();
        let made = for_task(&company, "Site").unwrap();
        assert!(made.id != site.id && made.id != notes.id && !made.hidden, "hidden projects aren't used");
        assert_eq!(made.name, "Site 2", "a hidden project keeps its name");
        assert_eq!(for_task(&company, " ").unwrap().id, made.id);
    }

    use super::*;

    /// A Loomfox root with one company; returns (tempdir, company path).
    pub(crate) fn company() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("loomfox/globes/demo");
        std::fs::create_dir_all(&globe).unwrap();
        let company = create_company(&globe, "Kitsune Studio").unwrap();
        (dir, company)
    }

    /// A git repository outside the Loomfox folder, with an identity for commits.
    pub(crate) fn outside_repo(dir: &Path) -> PathBuf {
        let repo = dir.join("elsewhere/site");
        std::fs::create_dir_all(&repo).unwrap();
        git::tests::run(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "# Site\n").unwrap();
        git::tests::run(&repo, &["add", "README.md"]);
        git::tests::run(&repo, &["commit", "-q", "-m", "Start Site"]);
        // The user added it and trusted it.
        git::trust(&repo).unwrap();
        repo
    }

    fn link(company: &Path, folder: &Path, kind: ProjectKind) -> Result<Project, String> {
        let name = free_name(&folder.file_name().unwrap().to_string_lossy(), &listed(company));
        create_project(company, &NewProject { name, kind, source: Source::Existing(folder.to_path_buf()), lead: None, trust_hooks: false }, &mut |_| {})
    }

    #[test]
    fn a_linked_folder_is_named_for_itself_then_with_a_number() {
        let (dir, company) = company();
        let repo = outside_repo(dir.path());
        let first = link(&company, &repo, ProjectKind::Code).unwrap();
        assert_eq!((first.name.as_str(), first.id.as_str()), ("site", "site"));
        let other = dir.path().join("work/site");
        std::fs::create_dir_all(&other).unwrap();
        let second = link(&company, &other, ProjectKind::Folder).unwrap();
        assert_eq!((second.name.as_str(), second.id.as_str()), ("site 2", "site-2"));
        assert_eq!(free_name("SITE", &listed(&company)), "SITE 3", "names are compared ignoring case");
        assert_eq!(next_id(&company, "Booking widget"), "booking-widget");
        assert_eq!(next_id(&company, "site"), "site-3", "every folder keeps its id taken");
    }

    #[test]
    fn a_folder_already_linked_is_found_even_hidden_or_by_another_path() {
        let (dir, company) = company();
        let repo = outside_repo(dir.path());
        assert!(linked_to(&company, &repo).is_none());
        let made = link(&company, &repo, ProjectKind::Code).unwrap();
        set_hidden(&company, &made.id, true).unwrap();
        let by_dots = repo.join("..").join("site");
        assert_eq!(linked_to(&company, &by_dots).map(|project| project.id), Some(made.id.clone()));
        assert!(link(&company, &repo, ProjectKind::Code).unwrap_err().contains("already the project site"));
    }

    #[test]
    fn undo_takes_the_link_away_and_leaves_the_folder() {
        let (dir, company) = company();
        let repo = outside_repo(dir.path());
        let made = link(&company, &repo, ProjectKind::Code).unwrap();
        undo_add(&company, &made.id).unwrap();
        assert!(!made.path.exists(), "Loomfox's entry is gone");
        assert!(repo.join("README.md").is_file() && repo.join(".git").is_dir(), "the user's folder is untouched");
        assert!(listed(&company).is_empty());
        // Adding it again gets the same name and id back.
        let again = link(&company, &repo, ProjectKind::Code).unwrap();
        assert_eq!(again.id, made.id);
        // Once it has a task, undo only takes it out of the list.
        std::fs::create_dir_all(again.path.join("tasks/opn-1")).unwrap();
        undo_add(&company, &again.id).unwrap();
        assert!(again.path.join("tasks/opn-1").is_dir());
        assert!(listed(&company).is_empty());
        assert!(repo.join("README.md").is_file());
    }

    #[test]
    fn new_companies_start_with_no_projects() {
        let (_dir, company) = company();
        assert!(company.ends_with("companies/kitsune_studio"));
        assert!(company.join("projects").is_dir());
        assert_eq!(std::fs::read_dir(company.join("projects")).unwrap().count(), 0);
    }

    /// The discovery project as older versions made it.
    #[test]
    fn a_company_is_renamed_in_place_but_never_to_another_companys_name() {
        let dir = tempfile::tempdir().unwrap();
        let globe = dir.path().join("globes/me");
        let first = create_company(&globe, "Sam's company").unwrap();
        create_company(&globe, "Harbor").unwrap();
        rename_company(&first, "Kiln and Co").unwrap();
        assert_eq!(crate::read_toml_str(&first.join("company.toml"), "name").as_deref(), Some("Kiln and Co"));
        assert!(rename_company(&first, "Harbor").unwrap_err().contains("company called"));
        // The folder keeps its id.
        assert!(first.is_dir());
    }

    fn old_discovery(company: &Path) -> PathBuf {
        let dir = company.join("projects/discovery");
        for sub in ["tasks", "sessions"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("project.toml"), project_toml("Discovery", ProjectKind::Folder, None, None)).unwrap();
        dir
    }

    #[test]
    fn an_untouched_discovery_project_goes_to_the_trash_and_a_used_one_stays() {
        let (dir, company) = company();
        let trash = dir.path().join("Trash");
        let discovery = old_discovery(&company);
        std::fs::write(discovery.join(".DS_Store"), "").unwrap();
        let moved = retire_discovery(&company, &trash).unwrap().unwrap();
        assert!(!discovery.exists() && moved.join("project.toml").is_file());
        assert_eq!(retire_discovery(&company, &trash).unwrap(), None);
        // Anything the user added keeps it.
        for touch in ["notes.md", "tasks/1-research.md", "rename"] {
            let discovery = old_discovery(&company);
            match touch {
                "rename" => {
                    set_name(&company, "discovery", "Market research").unwrap();
                },
                file => std::fs::write(discovery.join(file), "Interview three clinics.\n").unwrap(),
            }
            assert_eq!(retire_discovery(&company, &trash).unwrap(), None, "{touch}");
            std::fs::remove_dir_all(&discovery).unwrap();
        }
    }

    #[test]
    fn projects_come_from_four_sources() {
        let (dir, company) = company();
        let lines = std::cell::RefCell::new(Vec::new());
        let mut progress = |line: &str| lines.borrow_mut().push(line.to_string());
        let new =
            |name: &str, kind, source| NewProject { name: name.into(), kind, source, lead: None, trust_hooks: false };

        let booking =
            create_project(&company, &new("Booking App", ProjectKind::Code, Source::Init), &mut progress).unwrap();
        assert_eq!((booking.id.as_str(), booking.name.as_str()), ("booking-app", "Booking App"));
        assert_eq!(booking.repo(), Some(booking.path.join("repo")));
        assert_eq!(git::current_branch(&booking.path.join("repo")).as_deref(), Some("main"));
        assert!(booking.path.join("tasks").is_dir());

        let url = booking.path.join("repo").to_string_lossy().to_string();
        let copy = create_project(&company, &new("Booking copy", ProjectKind::Code, Source::Clone(url)), &mut progress)
            .unwrap();
        assert!(copy.path.join("repo/README.md").is_file());
        assert!(!lines.borrow().is_empty(), "clone progress was reported");
        // A clone's hooks don't run unless asked for; with the box ticked they do.
        assert!(!git::trusted(&copy.path.join("repo")));
        let url = booking.path.join("repo").to_string_lossy().to_string();
        let ticked = NewProject { trust_hooks: true, ..new("Booking trusted", ProjectKind::Code, Source::Clone(url)) };
        let ticked = create_project(&company, &ticked, &mut progress).unwrap();
        assert!(git::trusted(&ticked.path.join("repo")));

        let outside = outside_repo(dir.path());
        let site =
            create_project(&company, &new("Site", ProjectKind::Code, Source::Existing(outside.clone())), &mut progress)
                .unwrap();
        assert_eq!(site.repo(), Some(outside.real_path().unwrap()));
        assert!(!site.path.join("repo").exists());
        assert!(std::fs::read_to_string(site.path.join("project.toml")).unwrap().contains("repo = "));

        let notes = create_project(&company, &new("Notes", ProjectKind::Folder, Source::Empty), &mut progress).unwrap();
        assert_eq!((notes.kind, notes.repo()), (ProjectKind::Folder, None));
        assert_eq!(notes.work_dir(), notes.path);

        // Names are unique ignoring case; a clashing slug gets a suffix.
        assert!(create_project(&company, &new("booking app", ProjectKind::Code, Source::Init), &mut progress).is_err());
        let again =
            create_project(&company, &new("Booking-App!", ProjectKind::Code, Source::Init), &mut progress).unwrap();
        assert_eq!(again.id, "booking-app-2");
    }

    #[test]
    fn existing_folders_are_checked() {
        let (dir, company) = company();
        let mut progress = |_: &str| {};
        let new = |path: PathBuf, kind| NewProject {
            name: "X".into(),
            kind,
            source: Source::Existing(path),
            lead: None,
            trust_hooks: false,
        };
        let plain = dir.path().join("elsewhere/plain");
        std::fs::create_dir_all(&plain).unwrap();
        // Code needs a repository's top folder.
        assert!(create_project(&company, &new(plain.clone(), ProjectKind::Code), &mut progress).is_err());
        let repo = outside_repo(dir.path());
        std::fs::create_dir(repo.join("src")).unwrap();
        assert!(create_project(&company, &new(repo.join("src"), ProjectKind::Code), &mut progress).is_err());
        // Nothing inside the Loomfox folder, nor the folder holding it, nor relative paths.
        assert!(create_project(&company, &new(company.join("foxes"), ProjectKind::Folder), &mut progress).is_err());
        assert!(create_project(&company, &new(dir.path().to_path_buf(), ProjectKind::Folder), &mut progress).is_err());
        assert!(
            create_project(&company, &new(PathBuf::from("elsewhere/plain"), ProjectKind::Folder), &mut progress)
                .is_err()
        );
        // A plain folder is fine for a folder project.
        let made = create_project(&company, &new(plain.clone(), ProjectKind::Folder), &mut progress).unwrap();
        assert_eq!(made.work_dir(), plain.real_path().unwrap());
        // A failed clone leaves nothing behind.
        let bad = NewProject {
            name: "Gone".into(),
            kind: ProjectKind::Code,
            source: Source::Clone(dir.path().join("nope").to_string_lossy().into()),
            lead: None,
            trust_hooks: false,
        };
        assert!(create_project(&company, &bad, &mut progress).is_err());
        assert!(!company.join("projects/gone").exists());
        // Ids can't climb out.
        assert!(project_dir(&company, "..").is_err());
        assert!(project_dir(&company, "x").is_ok());
        // A folder that already is a project is refused.
        let error = create_project(&company, &new(plain.clone(), ProjectKind::Folder), &mut progress).unwrap_err();
        assert!(error.contains("is already the project X"), "{error}");
    }

    #[test]
    fn projects_are_renamed_hidden_and_removed() {
        let (dir, company) = company();
        let mut progress = |_: &str| {};
        let new = |name: &str, source| NewProject {
            name: name.into(),
            kind: ProjectKind::Code,
            source,
            lead: None,
            trust_hooks: false,
        };
        let booking = create_project(&company, &new("Booking", Source::Init), &mut progress).unwrap();
        let outside = outside_repo(dir.path());
        let site = create_project(&company, &new("Site", Source::Existing(outside.clone())), &mut progress).unwrap();

        let renamed = set_name(&company, "booking", "Clinic bookings").unwrap();
        assert_eq!((renamed.id.as_str(), renamed.name.as_str()), ("booking", "Clinic bookings"));
        assert!(set_name(&company, "booking", "site").unwrap_err().contains("a project called"));
        let text = std::fs::read_to_string(booking.path.join("project.toml")).unwrap();
        assert!(text.contains("kind = \"code\"") && text.contains("name = \"Clinic bookings\""), "{text}");

        assert!(set_hidden(&company, "site", true).unwrap().hidden);
        assert!(!set_hidden(&company, "site", false).unwrap().hidden);

        // Removing drops the entry; the user's folder and the project's files stay.
        let trash = dir.path().join("Trash");
        assert!(remove(&company, "site", Some(&trash)).unwrap_err().contains("never moves it"));
        assert!(matches!(remove(&company, "site", None).unwrap(), Removed::Dropped(_)));
        assert!(outside.join("README.md").is_file() && site.path.is_dir());
        let ids = |company: &Path| {
            let company = crate::Company { id: String::new(), name: String::new(), path: company.to_path_buf() };
            company.projects().into_iter().map(|p| p.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&company), ["booking"]);
        assert!(set_name(&company, "site", "Again").is_err());
        // The folder can be added again, under the same name.
        let again = create_project(&company, &new("Site", Source::Existing(outside.clone())), &mut progress).unwrap();
        assert_eq!(again.id, "site-2");

        // A project Loomfox made goes to the Trash only when asked.
        match remove(&company, "booking", Some(&trash)).unwrap() {
            Removed::Trashed(_, to) => assert!(to.join("repo/README.md").is_file() && to.starts_with(&trash)),
            other => panic!("{other:?}"),
        }
        assert!(!booking.path.exists());
    }
}
