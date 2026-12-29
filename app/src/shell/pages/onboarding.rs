//! First-run setup: a full-window flow on first launch (company, agents, the `loomfox` command,
//! the Loomfox skill, done), a Finish setup card and footer nudge while the command or the skill
//! is missing, and the same steps under Settings › Setup and in the + menu's search.
//!
//! The first step asks what brings the user here (entrepreneur or coder): that orders the
//! steps, and decides the mode Loomfox opens in, at launch and after Done. Each step is two
//! panes: the step on the left, its illustration on the right (see `illustrations`).
//!
//! The flow follows Orca's onboarding (one step at a time with progress marks, "Set up later",
//! Escape asking "Skip setup?" with "No, keep going", ⌘↵ to continue); the work itself is
//! `loomfox_core::setup` and `loomfox_core::agent_skill`, the same code `loomfox setup` and
//! `loomfox skills` run. Nothing is installed without a click: an agent only after its confirm sheet
//! (see `agent_install`), and every check runs off the UI thread.

use loomfox_core::platform::RealPath;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnimationExt, AnyElement, BoxShadow, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, Hsla, Interpolate,
    KeyDownEvent, SharedString, SpringAnimation, SpringPlayback, Window, div, hsla, point, prelude::*, px,
};
use loomfox_agents::catalog::{self, AgentSpec};
use loomfox_core::agent_skill::{self, State as SkillState, Target};
use loomfox_core::setup::{self, CliLink, ShellKind, Verified};

use crate::shell::organisms::agent_install::RunState;
use crate::shell::pages::phone_helper::{Busy, PhoneChoice};
use crate::shell::atoms::illustrations::{self, Art};
use crate::shell::organisms::menu::agent_mark;
use crate::shell::{CODE_MODE, COMPANIES_MODE, Shell};
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_LEFT, CHECK, CHEVRON_DOWN, CHEVRON_RIGHT, CIRCLE_ALERT, CIRCLE_CHECK, CIRCLE_DASHED, COPY, FOLDER, TERMINAL, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;
use crate::ui::motion;
use crate::ui::tooltip::Tooltip;
use crate::ui_state::SetupRecord;

/// The steps by kind. `onboarding.step` is a position in [`Shell::setup_order`]: both paths share
/// the first four steps, then the entrepreneur meets their CEO and the coder brings their skills.
/// The command and the skill aren't wizard steps: Connect on the agents step sets them up, and
/// Settings › Setup opens each in detail. Skipped steps are remembered by these names.
pub(in crate::shell) const STEPS: [&str; 10] = [
    "Your name",
    "Your company",
    "Your path",
    "Agents",
    "Your CEO",
    "Skills and memory",
    "Command line",
    "Skills",
    "Your phone",
    "Done",
];
pub(in crate::shell) const NAME: usize = 0;
const COMPANY: usize = 1;
const PATH: usize = 2;
pub(in crate::shell) const AGENTS: usize = 3;
const CEO: usize = 4;
const BRING: usize = 5;
pub(in crate::shell) const CLI: usize = 6;
pub(in crate::shell) const SKILLS: usize = 7;
/// How the user reaches this computer from a phone: Loomfox Cloud, the phone helper, or not now.
pub(in crate::shell) const PHONE: usize = 8;
const DONE: usize = 9;
/// The fifth step by path; the coder's is left out when there is nothing to bring. Both end
/// with the phone step before Done.
const ENTREPRENEUR_ORDER: [usize; 7] = [NAME, COMPANY, PATH, AGENTS, CEO, PHONE, DONE];
const CODER_ORDER: [usize; 7] = [NAME, COMPANY, PATH, AGENTS, BRING, PHONE, DONE];
/// The role of the lead the entrepreneur's path hires when the company has none (its name is the
/// first free suggested name), and the sample portrait it wears (the fox in the suit). Finding
/// the lead never reads the role: see `Shell::ceo`.
const CEO_ROLE: &str = "CEO";
const CEO_PORTRAIT: usize = 0;
/// The CEO step's examples: a chip's label, and the brief it fills in.
const BRIEF_IDEAS: [(&str, &str); 3] = [
    ("An online shop", "An online shop for handmade ceramics. I want a store page and weekly social posts first."),
    (
        "A YouTube channel",
        "A YouTube channel about home cooking. I want scripts, thumbnails and a posting schedule first.",
    ),
    (
        "A software product",
        "A simple app that helps small teams track invoices. I want a landing page and a first version first.",
    ),
];
/// The memory file in the CEO's folder that holds the brief from the CEO step.
pub(in crate::shell) const BRIEF_FILE: &str = "brief.md";

/// The flow's two panes: the step on the left, its illustration on the right.
const LEFT_W: f32 = 520.0;
/// The name step is one column, with no illustration.
const NAME_W: f32 = 560.0;
/// The path step has no illustration of its own: its two cards fill this width.
const WIDE_W: f32 = 760.0;
const ART_W: f32 = 440.0;
const ART_H: f32 = 420.0;
const PANE_GAP: f32 = 72.0;
/// A path card on the first step: half the left pane.
const CARD_W: f32 = (WIDE_W - 16.0) / 2.0;
/// The path cards' illustrations, letterboxed on cream so the step fits a laptop screen.
const PATH_ART_H: f32 = 160.0;

/// What brings the user to Loomfox, asked on the first step. It decides the step order and the
/// mode Loomfox opens in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum SetupPath {
    Entrepreneur,
    Coder,
}

impl SetupPath {
    pub const ALL: [SetupPath; 2] = [SetupPath::Entrepreneur, SetupPath::Coder];

    pub fn key(self) -> &'static str {
        match self {
            SetupPath::Entrepreneur => SetupRecord::ENTREPRENEUR,
            SetupPath::Coder => SetupRecord::CODER,
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|path| path.key() == key)
    }

    fn title(self) -> &'static str {
        match self {
            SetupPath::Entrepreneur => "I'm an entrepreneur",
            SetupPath::Coder => "I'm a coder",
        }
    }

    fn line(self) -> &'static str {
        match self {
            SetupPath::Entrepreneur => "Hire AI bots, approve their work and watch what they spend.",
            SetupPath::Coder => "Open your repositories and run AI agents side by side in tabs.",
        }
    }

    fn art(self) -> Art {
        match self {
            SetupPath::Entrepreneur => Art::PathEntrepreneur,
            SetupPath::Coder => Art::PathCoder,
        }
    }

    /// The mode it opens in: Companies or Code.
    pub fn mode(self) -> usize {
        match self {
            SetupPath::Entrepreneur => COMPANIES_MODE,
            SetupPath::Coder => CODE_MODE,
        }
    }

    pub fn mode_name(self) -> &'static str {
        match self {
            SetupPath::Entrepreneur => "Companies",
            SetupPath::Coder => "Code",
        }
    }
}

/// How long an agent may take to print its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(4);

/// One agent of the catalog, as found on the login shell's PATH.
#[derive(Clone, Debug)]
pub(in crate::shell) struct AgentFound {
    pub id: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// The catalog's recommendation order ([`catalog::AgentSpec::recommended`]).
    pub recommended: Option<u8>,
}

#[derive(Clone, Debug)]
pub(in crate::shell) struct SkillRow {
    pub target: Target,
    pub state: SkillState,
    /// Lines only in the installed copy, lines only in this build's.
    pub diff: Option<(usize, usize)>,
}

/// A place the coder's skills step found skills or memory in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct BringSource {
    pub title: &'static str,
    /// The agent whose logo marks it ("" for the shared library).
    pub agent: &'static str,
    /// Where, as shown: `~/.agents/skills`.
    pub shown: String,
    /// The skills (folders or loose `.md` files), or the memory files.
    pub items: Vec<PathBuf>,
    pub memory: bool,
}

impl BringSource {
    /// "48 skills", "2 files".
    pub fn count(&self) -> String {
        plural(self.items.len(), if self.memory { "file" } else { "skill" })
    }
}

/// What the coder could bring in from `home`: the shared skills.sh library, Claude Code's and
/// Codex's own skills (each skill once: a link into the library counts there), and the memory files
/// both read. Loomfox's own skill is left out; only places with something in them are listed.
pub(in crate::shell) fn scan_bring(home: &Path) -> Vec<BringSource> {
    let short = |path: &Path| match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    };
    let claude_skills = Target::by_agent("claude").map(|target| target.root(home)).unwrap_or_default();
    let places: [(&'static str, &'static str, PathBuf); 3] = [
        ("Shared skills (skills.sh)", "", loomfox_core::skills::store(home).join("skills")),
        ("Claude Code skills", "claude", claude_skills),
        ("Codex skills", "codex", loomfox_core::agents::codex_home(home).join("skills")),
    ];
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut sources: Vec<BringSource> = Vec::new();
    for (title, agent, dir) in places {
        let Some(level) = dir.parent() else { continue };
        let items: Vec<PathBuf> = loomfox_core::skills::level_skills(level)
            .into_iter()
            .filter(|skill| !skill.broken && !agent_skill::is_bundled(&skill.name))
            .filter_map(|skill| {
                let real = skill.entry.real_path().ok()?;
                if seen.contains(&real) {
                    return None;
                }
                seen.push(real);
                Some(skill.entry)
            })
            .collect();
        if !items.is_empty() {
            sources.push(BringSource { title, agent, shown: short(&dir), items, memory: false });
        }
    }
    let claude_md = claude_skills_parent(home).join("CLAUDE.md");
    let memory: Vec<PathBuf> =
        [claude_md, loomfox_core::agents::codex_home(home).join("AGENTS.md")].into_iter().filter(|path| path.is_file()).collect();
    if !memory.is_empty() {
        let shown = memory.iter().map(|path| short(path)).collect::<Vec<_>>().join(" · ");
        sources.push(BringSource { title: "Memory and instructions", agent: "claude", shown, items: memory, memory: true });
    }
    sources
}

/// Claude Code's own folder: where its skills folder is.
fn claude_skills_parent(home: &Path) -> PathBuf {
    loomfox_core::agents::claude_home(home)
}

/// Brings `items` into Loomfox's own folder (`{home}/.loomfox`): skills into `skills/`, memory
/// files into `memories/`, each a link to the original or a copy. Ones already there are left.
/// Returns how many came in, and the errors.
pub(in crate::shell) fn bring_in(home: &Path, sources: &[&BringSource], copy: bool) -> (usize, Vec<String>) {
    let level = home.join(".loomfox");
    let mode = if copy { loomfox_core::skills::Mode::Copy } else { loomfox_core::skills::Mode::Link };
    let mut brought = 0;
    let mut errors = Vec::new();
    for source in sources {
        for item in &source.items {
            let result = if source.memory { bring_memory(&level, item, copy) } else {
                let name = item.file_name().map(|name| name.to_string_lossy().trim_end_matches(".md").to_string());
                let have = loomfox_core::skills::level_skills(&level);
                if name.is_some_and(|name| have.iter().any(|skill| skill.name == name)) {
                    continue;
                }
                loomfox_core::skills::add_skill(&level, item, mode).map(|_| ())
            };
            match result {
                Ok(()) => brought += 1,
                Err(error) => errors.push(error),
            }
        }
    }
    errors.dedup();
    (brought, errors)
}

/// One memory file into `level/memories/`, linked or copied; left when one of that name is there.
fn bring_memory(level: &Path, file: &Path, copy: bool) -> Result<(), String> {
    let dir = level.join("memories");
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let name = file.file_name().ok_or("That memory file has no name.")?;
    let target = dir.join(name);
    if std::fs::symlink_metadata(&target).is_ok() {
        return Ok(());
    }
    let result = if copy {
        std::fs::copy(file, &target).map(|_| ())
    } else {
        loomfox_core::platform::link_or_copy(file, &target)
    };
    result.map_err(|error| format!("{}: {error}", target.display()))
}

/// Everything setup checks, read in one go off the UI thread.
#[derive(Clone, Debug)]
pub(in crate::shell) struct SetupStatus {
    pub home: PathBuf,
    pub bin: PathBuf,
    /// The CLI inside this app's bundle (or next to a development build).
    pub target: Option<PathBuf>,
    pub link: CliLink,
    pub shell: String,
    pub rc: Option<PathBuf>,
    pub rc_has_block: bool,
    pub line: String,
    /// Whether the bin folder is on the login shell's PATH; None when the shell didn't answer.
    pub on_path: Option<bool>,
    pub verified: Option<Verified>,
    pub skills_home: PathBuf,
    pub skills: Vec<SkillRow>,
    pub agents: Vec<AgentFound>,
    /// What the coder's skills step can bring in.
    pub bring: Vec<BringSource>,
}

impl SetupStatus {
    fn compute(specs: Vec<AgentSpec>) -> Self {
        let home = loomfox_core::platform::home().map(PathBuf::from).unwrap_or_default();
        let bin = setup::bin_dir(&home);
        let target = cli_target();
        let link = target.as_deref().map(|target| setup::cli_link(&bin, target)).unwrap_or(CliLink::Missing);
        let shell = setup::login_shell();
        let kind = ShellKind::of(&shell);
        let rc = kind.rc_file(&home);
        let rc_has_block = rc.as_deref().is_some_and(setup::rc_has_block);
        let line = kind.path_line(&bin, &home);
        let login_path = setup::login_path(&shell, setup::SHELL_TIMEOUT);
        let on_path = login_path.as_deref().map(|path| setup::path_has(path, &bin));
        let verified = if link == CliLink::Linked && on_path == Some(true) {
            setup::verify_cli(&shell, setup::SHELL_TIMEOUT)
        } else {
            None
        };
        // Agents: on the login shell's PATH, or the stub folder of checks and screenshots.
        let agent_path = std::env::var("LOOMFOX_AGENT_PATH")
            .ok()
            .filter(|path| !path.is_empty())
            .or(login_path)
            .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
        let found = catalog::detect(&specs, &agent_path);
        let mut agents: Vec<AgentFound> = specs
            .iter()
            // A mode of another agent (Claude Agent Teams) is set up with that agent.
            .filter(|spec| spec.builtin && spec.variant_of.is_none())
            .map(|spec| AgentFound {
                id: spec.id.clone(),
                name: spec.name.clone(),
                path: found.get(&spec.command).cloned().flatten(),
                version: None,
                recommended: spec.recommended,
            })
            .collect();
        std::thread::scope(|scope| {
            for agent in agents.iter_mut().filter(|agent| agent.path.is_some()) {
                scope.spawn(move || {
                    agent.version = agent.path.as_deref().and_then(|path| catalog::version(path, VERSION_TIMEOUT));
                });
            }
        });
        let skills_home = loomfox_core::skills::home().unwrap_or_else(|| home.clone());
        let installed = |id: &str| agents.iter().any(|agent| agent.id == id && agent.path.is_some());
        let skills =
            agent_skill::applicable(&skills_home, |id| installed(id) || catalog::variant_of(id).is_some_and(installed))
                .into_iter()
                .map(|target| SkillRow {
                    state: agent_skill::state(&skills_home, target),
                    diff: agent_skill::diff_summary(&skills_home, target),
                    target,
                })
                .collect();
        let bring = scan_bring(&skills_home);
        Self { home, bin, target, link, shell, rc, rc_has_block, line, on_path, verified, skills_home, skills, agents, bring }
    }

    pub fn cli_done(&self) -> bool {
        self.link == CliLink::Linked && self.on_path == Some(true)
    }

    /// Reads the skill folders again (a few small files), so a write shows at once instead of
    /// waiting for a whole check, which may be busy or may have read them before the write.
    pub fn refresh_skills(&mut self) {
        for row in &mut self.skills {
            row.state = agent_skill::state(&self.skills_home, row.target);
            row.diff = agent_skill::diff_summary(&self.skills_home, row.target);
        }
    }

    pub fn skills_done(&self) -> bool {
        self.skills.iter().all(|row| matches!(row.state, SkillState::Current | SkillState::Linked))
    }

    /// A skill Loomfox wrote earlier, from another build.
    pub fn skill_update(&self) -> bool {
        self.skills.iter().any(|row| matches!(row.state, SkillState::Outdated(_) | SkillState::New(_)))
    }

    /// A skill new in this build that isn't installed yet where the others are.
    pub fn skill_new(&self) -> bool {
        !self.new_skills().is_empty()
    }

    /// The skills new in this build, not yet installed where Loomfox's others are, once each.
    pub fn new_skills(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = Vec::new();
        for row in &self.skills {
            if let SkillState::New(new) = &row.state {
                for name in new {
                    if !names.contains(name) {
                        names.push(name);
                    }
                }
            }
        }
        names
    }

    pub(in crate::shell) fn found(&self) -> impl Iterator<Item = &AgentFound> {
        self.agents.iter().filter(|agent| agent.path.is_some())
    }

    /// The best-ranked agent found, else the best-ranked of all (as [`catalog::recommended`]).
    fn recommended(&self) -> &str {
        fn best<'a>(list: impl Iterator<Item = &'a AgentFound>) -> Option<&'a AgentFound> {
            list.filter(|agent| agent.recommended.is_some()).min_by_key(|agent| agent.recommended)
        }
        best(self.found()).or_else(|| best(self.agents.iter())).map(|agent| agent.id.as_str()).unwrap_or_default()
    }

    fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    pub(in crate::shell) fn rc_name(&self) -> String {
        self.rc.as_deref().map(|rc| self.short(rc)).unwrap_or_else(|| "your shell's startup file".into())
    }
}

/// The CLI to link: `LOOMFOX_CLI_TARGET`, else `Contents/Resources/bin/loomfox` in this app's
/// bundle, else the `loomfox` next to a development build.
fn cli_target() -> Option<PathBuf> {
    if let Some(target) = std::env::var_os("LOOMFOX_CLI_TARGET").filter(|target| !target.is_empty()) {
        return Some(PathBuf::from(target));
    }
    let exe = std::env::current_exe().ok()?;
    let exe = exe.real_path().unwrap_or(exe);
    let dir = exe.parent()?;
    let bundled = dir.parent()?.join("Resources/bin/loomfox");
    if dir.ends_with("Contents/MacOS") && bundled.is_file() {
        return Some(bundled);
    }
    Some(dir.join("loomfox")).filter(|sibling| sibling.is_file())
}

/// Setup writes outside the Loomfox folder. Screenshot builds write only into a home of their own:
/// `HOME` and `LOOMFOX_SKILLS_HOME` the same folder, with `LOOMFOX_BIN_DIR` inside it.
fn writes_allowed() -> Result<(), String> {
    if cfg!(test) {
        return Err("Setup doesn't write in tests.".into());
    }
    if cfg!(feature = "screenshot") {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let ok = match (var("HOME"), var("LOOMFOX_SKILLS_HOME"), var("LOOMFOX_BIN_DIR")) {
            (Some(home), Some(skills), Some(bin)) => home == skills && bin.starts_with(&home),
            _ => false,
        };
        if !ok {
            return Err("This build only sets up a test home.".into());
        }
    }
    Ok(())
}

/// Whether setup runs at all: always, except screenshot builds without `LOOMFOX_SCREENSHOT_SETUP`
/// (so the other checks never read the user's shell).
fn setup_enabled() -> bool {
    !cfg!(test) && (!cfg!(feature = "screenshot") || std::env::var_os("LOOMFOX_SCREENSHOT_SETUP").is_some())
}

pub(in crate::shell) struct OnboardingUi {
    pub open: bool,
    pub step: usize,
    pub status: Option<SetupStatus>,
    pub checking: bool,
    /// A check was asked for while one ran: it runs again after, as that one may have read
    /// things before they changed.
    pub recheck: bool,
    pub skip_confirm: bool,
    pub rc_confirm: bool,
    /// The skill folder whose edited copy Replace would overwrite.
    pub replace_confirm: Option<Target>,
    /// The Finish setup card was closed for this run.
    pub card_closed: bool,
    /// Settings shows its Setup page.
    pub settings_page: bool,
    /// What the last action did: (worked, text).
    pub message: Option<(bool, String)>,
    /// The first check decides whether the flow or the card shows.
    pub first_check: bool,
    /// The flow takes keyboard focus at the next draw (after it opens or a dialog closes).
    pub needs_focus: bool,
    pub company_name: Entity<TextInput>,
    pub focus: FocusHandle,
    /// What brings the user here, picked on the first step.
    pub path: Option<SetupPath>,
    /// The path card under the pointer.
    pub path_hover: Option<usize>,
    /// Counts step changes: each plays the new step's entrance once.
    pub generation: usize,
    /// 1 after Continue, -1 after Back: the side the next step slides in from.
    pub direction: f32,
    /// The user's name on the first step, prefilled from the Mac account's full name.
    pub user_name: Entity<TextInput>,
    /// The globe's light on the first step: the hue of the GOD's starburst (the user is never a
    /// fox).
    pub user_hue: u16,
    /// The globe's name on the first step.
    pub globe_name: Entity<TextInput>,
    /// The first step's name came from the Mac account (its hint says so).
    pub name_from_mac: bool,
    /// A picture picked on the first step, kept as the user's avatar when the step is left.
    pub user_picture: Option<PathBuf>,
    /// The agents step shows every agent, not only the installed ones and the recommended one.
    pub agents_more: bool,
    /// The agent whose install panel is open on the agents step.
    pub install_open: Option<String>,
    /// Agents to connect once their install finishes ("Install and connect").
    pub connect_after: Vec<String>,
    /// A step shown on its own, outside the wizard (the command or the skill, from Settings ›
    /// Setup or the Finish setup card), by kind.
    pub detail: Option<usize>,
    /// The CEO step's brief ("What are you building?").
    pub brief: Entity<TextInput>,
    /// The coder's sources left unchecked, by index in [`SetupStatus::bring`].
    pub bring_off: Vec<usize>,
    /// Copy rather than link (Link is the default).
    pub bring_copy: bool,
    /// What the skills step brought in, for Done: "48 skills and memory, linked".
    pub brought: Option<String>,
    /// The last Install of the Loomfox skills, played row by row.
    pub skill_run: Option<SkillRun>,
    /// How the user reaches this computer from a phone, picked on the phone step (nothing until
    /// they pick).
    pub phone: Option<PhoneChoice>,
    /// The window's height at the last draw, so the phone step's body scrolls in a small window.
    pub view_h: std::cell::Cell<f32>,
}

/// One Install of the Loomfox skills: what each folder's write did, in row order. The writes
/// are done before the run starts; the sheet then shows them one row at a time, [`STAGGER`]
/// apart, so the user sees it happen. A row only shows a check if its write worked.
#[derive(Clone, Debug)]
pub(in crate::shell) struct SkillRun {
    /// When the sheet first drew the run: it plays from there, not from the click.
    pub started: std::cell::Cell<Option<std::time::Instant>>,
    /// Unix seconds, for "Installed 5m ago".
    pub at: u64,
    pub rows: Vec<(&'static str, Result<SkillOutcome, String>)>,
    /// Counts runs, so each one plays its rows' entrances once.
    pub generation: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum SkillOutcome {
    Installed,
    /// From this earlier version.
    Updated(String),
}

/// Where a row of the skills sheet is in a run.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RowPhase {
    Pending,
    Installing,
    Done(Result<SkillOutcome, String>),
}

/// How far apart the rows of a run resolve.
const STAGGER: Duration = Duration::from_millis(100);

impl SkillRun {
    /// Where `id`'s row is `elapsed` into the run; None for a folder the run didn't write.
    /// Without motion every row resolves at once.
    fn phase(&self, id: &str, elapsed: Duration, reduced: bool) -> Option<RowPhase> {
        let ix = self.rows.iter().position(|(row, _)| *row == id)?;
        let result = self.rows[ix].1.clone();
        if reduced {
            return Some(RowPhase::Done(result));
        }
        let start = STAGGER * ix as u32;
        Some(if elapsed < start {
            RowPhase::Pending
        } else if elapsed < start + STAGGER {
            RowPhase::Installing
        } else {
            RowPhase::Done(result)
        })
    }

    /// How far the run has played; it starts at the first call (the first draw after the writes).
    fn elapsed(&self) -> Duration {
        let started = self.started.get().unwrap_or_else(std::time::Instant::now);
        self.started.set(Some(started));
        started.elapsed()
    }

    /// How long the run plays.
    fn length(&self) -> Duration {
        STAGGER * self.rows.len() as u32
    }
}

/// `v0.1.0` for a build's version `0.1.0+c1115ef6`.
fn short_version(version: &str) -> String {
    format!("v{}", version.split('+').next().unwrap_or(version))
}

/// How an older copy's version (`0.1.2+1a2b3c4d`, or `older` / `unversioned` when it had none)
/// relates to `build`'s: `Some(true)` the same app version (only the skills' build differs),
/// `Some(false)` another, `None` not known.
fn same_version(old: &str, build: &str) -> Option<bool> {
    let version = |text: &str| text.split('+').next().filter(|v| v.starts_with(|c: char| c.is_ascii_digit())).map(str::to_string);
    Some(version(old)? == version(build)?)
}

/// "Updated v0.1.2 → v0.1.3", "Updated to this build" (same version, newer skills), "Updated".
fn updated_text(old: &str, build: &str) -> String {
    match same_version(old, build) {
        Some(false) => format!("Updated {} → {}", short_version(old), short_version(build)),
        Some(true) => "Updated to this build".into(),
        None => "Updated".into(),
    }
}

/// "Update ready · v0.1.2 → v0.1.3", or "Update ready · newer v0.1.3 build" when only the build differs.
fn ready_text(old: &str, build: &str) -> String {
    match same_version(old, build) {
        Some(false) => format!("Update ready · {} → {}", short_version(old), short_version(build)),
        Some(true) => format!("Update ready · newer {} build", short_version(build)),
        None => "Update ready".into(),
    }
}

impl OnboardingUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            open: false,
            step: 0,
            status: None,
            checking: false,
            recheck: false,
            skip_confirm: false,
            rc_confirm: false,
            replace_confirm: None,
            card_closed: false,
            settings_page: false,
            message: None,
            first_check: true,
            needs_focus: false,
            company_name: cx.new(|cx| TextInput::new(cx).font_size(px(20.0)).bare().placeholder("Name")),
            focus: cx.focus_handle(),
            path: None,
            path_hover: None,
            generation: 0,
            direction: 1.0,
            user_name: cx.new(|cx| TextInput::new(cx).font_size(px(20.0)).placeholder("Your name")),
            user_hue: 0,
            globe_name: cx.new(|cx| TextInput::new(cx).font_size(px(20.0)).placeholder("My globe")),
            name_from_mac: false,
            user_picture: None,
            agents_more: false,
            install_open: None,
            connect_after: Vec::new(),
            detail: None,
            brief: cx.new(|cx| {
                TextInput::new(cx)
                    .multi_line(4)
                    .placeholder("A sentence or two is plenty. What it is, who it’s for, what you want first.")
            }),
            bring_off: Vec::new(),
            bring_copy: false,
            brought: None,
            skill_run: None,
            phone: None,
            view_h: std::cell::Cell::new(0.0),
        }
    }
}

// State and actions.
impl Shell {
    /// Reads everything setup checks, off the UI thread, then shows what is due: on the first
    /// check, the flow (never set up) or nothing (the card shows itself while something is missing).
    pub(in crate::shell) fn check_setup(&mut self, cx: &mut Context<Self>) {
        if !setup_enabled() {
            return;
        }
        if self.onboarding.checking {
            self.onboarding.recheck = true;
            return;
        }
        self.onboarding.checking = true;
        let specs = if self.agents.specs.is_empty() { catalog::builtins() } else { self.agents.specs.clone() };
        let task = cx.background_executor().spawn(async move { SetupStatus::compute(specs) });
        cx.spawn(async move |this, cx| {
            let mut status = task.await;
            let _ = this.update(cx, |this, cx| {
                this.onboarding.checking = false;
                // The skills as they are now: one written during the check reads current.
                status.refresh_skills();
                this.onboarding.status = Some(status);
                if std::mem::take(&mut this.onboarding.recheck) {
                    this.check_setup(cx);
                }
                this.check_install_tools(cx);
                if !this.onboarding.connect_after.is_empty() {
                    this.installed_then_connect(cx);
                }
                if std::mem::take(&mut this.onboarding.first_check) {
                    this.first_setup_check(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Never set up: the flow, unless Loomfox was in use before setup existed (it remembers how
    /// companies were shown); then, as Orca does for its upgrades, setup counts as done and the
    /// Finish setup card shows whatever is missing.
    fn first_setup_check(&mut self, cx: &mut Context<Self>) {
        if self.projects.state.setup.is_some() {
            return;
        }
        if !self.projects.state.companies.is_empty() {
            self.record_setup("existing", cx);
            return;
        }
        self.onboarding.open = true;
        self.onboarding.step = 0;
        // Entrepreneur is picked to begin with, so Continue always means something.
        self.onboarding.path = Some(self.saved_path().unwrap_or(SetupPath::Entrepreneur));
        self.prefill_profile(cx);
        self.onboarding.needs_focus = true;
    }

    /// The first step's name and light: as saved, else the Mac account's full name.
    fn prefill_profile(&mut self, cx: &mut Context<Self>) {
        if !self.onboarding.user_name.read(cx).text().is_empty() {
            return;
        }
        let profile = self.projects.state.profile.clone();
        let (name, from_mac) =
            if profile.name.trim().is_empty() { (mac_full_name(), true) } else { (profile.name, false) };
        self.onboarding.name_from_mac = from_mac && !name.is_empty();
        self.onboarding.user_hue = self.active_globe().map(|globe| globe.hue).unwrap_or(0);
        // A globe named in its globe.toml keeps that name; one named only by its folder doesn't.
        let named = self.active_globe().map(|globe| globe.name.clone()).filter(|name| {
            self.active_globe().is_some_and(|globe| &globe.account != name)
        });
        if let Some(globe) = named {
            self.onboarding.globe_name.update(cx, |input, cx| input.prefill(globe, cx));
        }
        self.onboarding.user_name.update(cx, |input, cx| input.prefill(name, cx));
        self.follow_user_name(cx);
    }

    /// The name typed on the first step changed: the company's default name follows it.
    pub(in crate::shell) fn follow_user_name(&mut self, cx: &mut Context<Self>) {
        let default = match self.current_company() {
            Some(company) => company.name.clone(),
            None => self.default_company_name(cx),
        };
        self.onboarding.company_name.update(cx, |input, cx| input.set_placeholder(default, cx));
        let globe = globe_name_for(&self.typed_user_name(cx));
        self.onboarding.globe_name.update(cx, |input, cx| input.set_placeholder(globe, cx));
        cx.notify();
    }

    /// The globe's name on the first step: as typed, else "{first name}'s globe".
    fn chosen_globe_name(&self, cx: &gpui::App) -> String {
        let typed = self.onboarding.globe_name.read(cx).text().trim().to_string();
        if typed.is_empty() { globe_name_for(&self.typed_user_name(cx)) } else { typed }
    }

    /// The first step's globe: makes it when there is none, else names the active one; either way
    /// with the light picked. A refused name stays, saying why.
    fn name_globe(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.chosen_globe_name(cx);
        let hue = self.onboarding.user_hue;
        let made = match (self.active_globe().map(|globe| globe.path.clone()), self.root.clone()) {
            (Some(path), _) => loomfox_core::globe_new::set_identity(&path, &name, hue).map(|()| None),
            (None, Some(root)) => std::fs::create_dir_all(&root)
                .map_err(|error| format!("{}: {error}", root.display()))
                .and_then(|()| {
                    let new = loomfox_core::globe_new::NewGlobe { name: name.clone(), hue, ..Default::default() };
                    loomfox_core::globe_new::create(&root, &new)
                })
                .map(|made| Some(made.globe.account)),
            (None, None) => Err("No home folder for Loomfox.".into()),
        };
        match made {
            Ok(Some(account)) => {
                if !self.switch_globe(&account, window, cx) {
                    self.onboarding.message = Some((false, t!("main.globe_not_opened").into_owned()));
                    cx.notify();
                    return false;
                }
            },
            Ok(None) => self.reload_globes(),
            Err(error) => {
                self.onboarding.message = Some((false, error));
                cx.notify();
                return false;
            },
        }
        true
    }

    /// The company the flow would make (or the one chosen), for the click checks.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn welcome_company_name(&self, cx: &gpui::App) -> String {
        if !self.companies.is_empty() {
            return self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        }
        let typed = self.onboarding.company_name.read(cx).text().trim().to_string();
        chosen_company_name(&typed, &self.default_company_name(cx))
    }

    /// The name on the first step, trimmed.
    fn typed_user_name(&self, cx: &gpui::App) -> String {
        self.onboarding.user_name.read(cx).text().trim().to_string()
    }

    /// The first word of the name on the first step.
    fn first_name(&self, cx: &gpui::App) -> Option<String> {
        self.typed_user_name(cx).split_whitespace().next().map(str::to_string)
    }

    /// "{first name}'s company" from the name on the first step, else "My company".
    fn default_company_name(&self, cx: &gpui::App) -> String {
        company_name_for(&self.typed_user_name(cx))
    }

    /// Keeps the first step's name, light and picture for the labels that would say "You".
    fn save_user_profile(&mut self, cx: &mut Context<Self>) {
        let profile =
            crate::ui_state::Profile { name: self.typed_user_name(cx), light: self.projects.state.profile.light };
        if profile != self.projects.state.profile {
            self.projects.state.profile = profile;
            self.projects.state.save();
        }
        if let Some(picture) = self.onboarding.user_picture.take()
            && let Err(error) = crate::shell::molecules::foxes::set_you_picture(&picture)
        {
            self.onboarding.message = Some((false, error));
        }
    }

    /// The user's name where a label would say "You"; "You" when no name was given.
    pub(in crate::shell) fn user_label(&self) -> String {
        let name = self.projects.state.profile.name.trim();
        if name.is_empty() { "You".into() } else { name.to_string() }
    }

    /// The user's own picture, else the starburst in the active globe's light.
    pub(in crate::shell) fn user_avatar(&self, size: f32, theme: &Theme) -> AnyElement {
        crate::shell::molecules::foxes::you_avatar(size, theme)
    }

    /// The avatar the flow shows while it runs: a picture picked on the first step, the one
    /// saved, else the starburst in the light being picked.
    fn flow_avatar(&self, size: f32) -> AnyElement {
        let radius = px(size * 0.1875);
        let picture = self.onboarding.user_picture.clone().or_else(crate::shell::molecules::foxes::you_picture);
        match picture {
            Some(path) => gpui::img(path).flex_none().size(px(size)).rounded(radius).into_any_element(),
            None => crate::shell::atoms::starburst::starburst(self.onboarding.user_hue, size),
        }
    }

    /// The first step's "Upload a photo": a PNG, JPEG or WebP, kept when the step is left.
    fn pick_user_picture(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as your picture".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                match loomfox_core::fox::Portrait::from_file(&path) {
                    Ok(_) => {
                        this.onboarding.user_picture = Some(path);
                        this.onboarding.message = None;
                    },
                    Err(error) => this.onboarding.message = Some((false, error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The path picked when setup ran, if any.
    pub(in crate::shell) fn saved_path(&self) -> Option<SetupPath> {
        self.projects.state.setup.as_ref().and_then(|record| record.path.as_deref()).and_then(SetupPath::from_key)
    }

    fn record_setup(&mut self, outcome: &str, cx: &mut Context<Self>) {
        let old = self.projects.state.setup.take().unwrap_or_default();
        self.projects.state.setup = Some(finished_record(old, outcome, self.onboarding.path, self.onboarding.phone));
        self.projects.state.save();
        cx.notify();
    }

    /// Picks the path. Once setup has been finished it is saved at once (Settings › Setup, or the
    /// flow run again); during the first run, when the flow ends.
    pub(in crate::shell) fn choose_path(&mut self, path: SetupPath, cx: &mut Context<Self>) {
        self.onboarding.path = Some(path);
        if let Some(record) = self.projects.state.setup.as_mut().filter(|record| !record.outcome.is_empty()) {
            record.path = Some(path.key().into());
            self.projects.state.save();
        }
        cx.notify();
    }

    /// The phone step's choice when setup ran, if any.
    pub(in crate::shell) fn saved_phone(&self) -> Option<PhoneChoice> {
        self.projects.state.setup.as_ref().and_then(|record| record.phone.as_deref()).and_then(PhoneChoice::from_key)
    }

    /// Picks how the phone reaches this computer, saved at once once setup has been finished
    /// (as [`Self::choose_path`]). Not while the helper installs.
    pub(in crate::shell) fn choose_phone(&mut self, choice: PhoneChoice, cx: &mut Context<Self>) {
        if self.phones.helper.busy == Some(Busy::Installing) {
            return;
        }
        if self.onboarding.phone != Some(choice) {
            self.phones.helper.error = None;
        }
        self.onboarding.phone = Some(choice);
        self.onboarding.message = None;
        if let Some(record) = self.projects.state.setup.as_mut().filter(|record| !record.outcome.is_empty()) {
            record.phone = Some(choice.key().into());
            self.projects.state.save();
        }
        cx.notify();
    }

    /// Whether the phone helper answers now.
    fn helper_running(&self) -> bool {
        self.phones.helper.probe.as_ref().is_some_and(|probe| probe.running().is_some())
    }

    /// The steps by kind, in the order of the chosen path (the entrepreneur's when none is). The
    /// coder's skills step is left out once a check found nothing to bring.
    pub(in crate::shell) fn setup_order(&self) -> Vec<usize> {
        match self.onboarding.path {
            Some(SetupPath::Coder) => {
                let nothing = self.onboarding.status.as_ref().is_some_and(|status| status.bring.is_empty());
                CODER_ORDER.into_iter().filter(|kind| !(nothing && *kind == BRING)).collect()
            },
            _ => ENTREPRENEUR_ORDER.to_vec(),
        }
    }

    /// The last position: Done.
    fn last_step(&self) -> usize {
        self.setup_order().len() - 1
    }

    /// The kind of the step shown.
    pub(in crate::shell) fn setup_kind(&self) -> usize {
        self.onboarding.detail.unwrap_or_else(|| {
            let order = self.setup_order();
            order[self.onboarding.step.min(order.len() - 1)]
        })
    }

    fn position_of(&self, kind: usize) -> usize {
        self.setup_order().iter().position(|step| *step == kind).unwrap_or(0)
    }

    /// Opens the flow at the step of kind `kind` and checks again.
    pub fn open_setup(&mut self, kind: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.path.is_none() {
            self.onboarding.path = self.saved_path();
        }
        if self.onboarding.phone.is_none() {
            self.onboarding.phone = self.saved_phone();
        }
        let kind = kind.min(DONE);
        // Each path's own step opens that path.
        match kind {
            CEO => self.onboarding.path = Some(SetupPath::Entrepreneur),
            BRING => self.onboarding.path = Some(SetupPath::Coder),
            _ => {},
        }
        if self.setup_order().contains(&kind) || (kind == BRING && self.onboarding.path == Some(SetupPath::Coder)) {
            let position = self.position_of(kind);
            self.open_setup_at(position, window, cx);
            return;
        }
        // The command or the skill: that step alone, over the app.
        self.prefill_profile(cx);
        self.close_menu(cx);
        self.agent_settings.open = false;
        self.onboarding.open = true;
        self.onboarding.detail = Some(kind);
        self.onboarding.generation += 1;
        self.onboarding.direction = 1.0;
        self.onboarding.message = None;
        self.onboarding.skip_confirm = false;
        window.focus(&self.onboarding.focus, cx);
        self.check_setup(cx);
        cx.notify();
    }

    /// Closes a step shown on its own.
    fn close_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.open = false;
        self.onboarding.detail = None;
        self.onboarding.message = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Opens the flow at position `step` and checks again.
    pub fn open_setup_at(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.path.is_none() {
            self.onboarding.path = Some(self.saved_path().unwrap_or(SetupPath::Entrepreneur));
        }
        if self.onboarding.phone.is_none() {
            self.onboarding.phone = self.saved_phone();
        }
        self.prefill_profile(cx);
        self.close_menu(cx);
        self.agent_settings.open = false;
        self.onboarding.open = true;
        self.onboarding.detail = None;
        self.enter_step(step, window, cx);
        self.onboarding.skip_confirm = false;
        window.focus(&self.onboarding.focus, cx);
        self.check_setup(cx);
        cx.notify();
    }

    /// The first step that still needs something, for Finish setup.
    fn first_missing_step(&self) -> usize {
        match &self.onboarding.status {
            _ if self.companies.is_empty() => NAME,
            Some(status) if !status.cli_done() => CLI,
            Some(status) if !status.skills_done() => SKILLS,
            _ => DONE,
        }
    }

    fn step_done(&self, step: usize) -> Option<bool> {
        let status = self.onboarding.status.as_ref();
        match step {
            COMPANY => Some(!self.companies.is_empty()),
            AGENTS => status.map(|status| status.found().any(|agent| self.connected(&agent.id))),
            CEO => Some(self.ceo().is_some_and(|(company, fox)| brief_path(&company.path, &fox.id).is_file())),
            BRING => Some(self.onboarding.brought.is_some()),
            CLI => status.map(|status| status.cli_done() && status.verified.is_some()),
            SKILLS => status.map(SetupStatus::skills_done),
            // This computer counts once the helper answers: a failed install is passed over.
            PHONE => Some(match self.onboarding.phone {
                None => false,
                Some(PhoneChoice::ThisComputer) => self.helper_running(),
                Some(_) => true,
            }),
            _ => None,
        }
    }

    /// Notes step `kind` as passed over, when it isn't done.
    fn note_skipped(&mut self, kind: usize) {
        if self.step_done(kind) == Some(false) {
            let record = self.projects.state.setup.get_or_insert_with(SetupRecord::default);
            if !record.skipped.iter().any(|name| name == STEPS[kind]) {
                record.skipped.push(STEPS[kind].into());
            }
        }
    }

    pub(in crate::shell) fn setup_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.detail.is_some() {
            self.close_detail(window, cx);
            return;
        }
        let kind = self.setup_kind();
        match kind {
            DONE => {
                self.finish_setup("completed", window, cx);
                return;
            },
            NAME => {
                self.save_user_profile(cx);
                if !self.name_globe(window, cx) {
                    return;
                }
            },
            // The company is made (or renamed) from its name, "{first name}'s company" if none.
            COMPANY if !self.name_company(window, cx) => return,
            // Connect all and continue: stays, saying why, when one didn't connect.
            AGENTS if !self.connect_all(cx) => return,
            CEO if !self.send_brief(cx) => return,
            BRING => self.bring_now(cx),
            // Nothing is picked for the user: Continue asks for a choice. This computer installs
            // the helper first and stays to show how it went.
            PHONE => match self.onboarding.phone {
                None => {
                    self.onboarding.message = Some((false, t!("setup.phone_pick").into_owned()));
                    cx.notify();
                    return;
                },
                Some(PhoneChoice::ThisComputer) if self.phones.helper.busy.is_some() => return,
                Some(PhoneChoice::ThisComputer) if !self.helper_running() => {
                    self.install_helper(cx);
                    return;
                },
                Some(choice) => self.choose_phone(choice, cx),
            },
            _ => {},
        }
        self.note_skipped(kind);
        self.enter_step(self.onboarding.step + 1, window, cx);
    }

    /// "Skip for now": the company keeps its default name, the brief isn't sent, nothing is
    /// brought in.
    fn setup_skip_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.setup_kind();
        if kind == COMPANY {
            self.onboarding.company_name.update(cx, |input, cx| input.prefill("", cx));
            if !self.name_company(window, cx) {
                return;
            }
        }
        self.note_skipped(kind);
        self.enter_step(self.onboarding.step + 1, window, cx);
    }

    fn setup_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.detail.is_some() {
            self.close_detail(window, cx);
            return;
        }
        self.enter_step(self.onboarding.step.saturating_sub(1), window, cx);
    }

    /// Goes to position `step`. Meeting the CEO hires it first, once.
    fn enter_step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let step = step.min(self.last_step());
        self.onboarding.detail = None;
        if step != self.onboarding.step || !self.onboarding.open {
            self.onboarding.direction = if step < self.onboarding.step { -1.0 } else { 1.0 };
            self.onboarding.generation += 1;
        }
        self.onboarding.step = step;
        self.onboarding.message = None;
        self.onboarding.path_hover = None;
        self.onboarding.install_open = None;
        if self.setup_kind() == CEO {
            self.ensure_ceo(cx);
        }
        window.focus(&self.onboarding.focus, cx);
        cx.notify();
    }

    fn finish_setup(&mut self, outcome: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.open = false;
        self.onboarding.detail = None;
        self.onboarding.skip_confirm = false;
        // Steps finished since they were passed over aren't skipped any more.
        let done: Vec<&str> =
            (0..DONE).filter(|step| self.step_done(*step) == Some(true)).map(|step| STEPS[step]).collect();
        if let Some(record) = self.projects.state.setup.as_mut() {
            record.skipped.retain(|name| !done.contains(&name.as_str()));
        }
        self.save_user_profile(cx);
        self.record_setup(outcome, cx);
        // Done opens the chosen mode.
        if let Some(path) = self.onboarding.path {
            self.mode = path.mode();
        }
        self.focus_active(window, cx);
    }

    /// ⌘↵ continues; Escape asks whether to skip setup.
    fn setup_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        if self.onboarding.skip_confirm || self.onboarding.rc_confirm || self.onboarding.replace_confirm.is_some() {
            return;
        }
        match keys.key.as_str() {
            "enter" if keys.modifiers.platform && !keys.modifiers.alt && !keys.modifiers.shift => {
                cx.stop_propagation();
                self.setup_continue(window, cx);
            },
            "escape" if self.onboarding.detail.is_some() => {
                cx.stop_propagation();
                self.close_detail(window, cx);
            },
            "escape" => {
                cx.stop_propagation();
                self.onboarding.skip_confirm = true;
                cx.notify();
            },
            // The path cards: ← and → pick one, Enter goes on.
            "left" | "right" | "enter"
                if self.setup_kind() == PATH
                    && self.onboarding.focus.is_focused(window)
                    && !keys.modifiers.platform
                    && !keys.modifiers.alt
                    && !keys.modifiers.control
                    && !keys.modifiers.shift =>
            {
                cx.stop_propagation();
                match keys.key.as_str() {
                    "left" => self.choose_path(SetupPath::Entrepreneur, cx),
                    "right" => self.choose_path(SetupPath::Coder, cx),
                    _ => self.setup_continue(window, cx),
                }
            },
            _ => {},
        }
    }

    /// Makes company `name` in the active globe (one is made first when there is none).
    pub(in crate::shell) fn make_company(&mut self, name: &str) -> Result<PathBuf, String> {
        loomfox_core::project::create_company(&self.first_globe()?, name)
    }

    /// The active globe's folder; with no globe yet, a new one ("{first name}'s globe", else
    /// "My globe") made and made active.
    pub(in crate::shell) fn first_globe(&mut self) -> Result<PathBuf, String> {
        if let Some(globe) = self.active_globe() {
            return Ok(globe.path.clone());
        }
        let root = self.root.clone().ok_or("No home folder for Loomfox.")?;
        std::fs::create_dir_all(&root).map_err(|error| format!("Could not make {}: {error}", root.display()))?;
        let name = globe_name_for(&self.projects.state.profile.name);
        let made = loomfox_core::globe_new::create(&root, &loomfox_core::globe_new::NewGlobe { name, ..Default::default() })?;
        data_activate(self, &made.globe.account);
        Ok(made.globe.path)
    }

    /// The company step: makes the first company from the name typed (else "{first name}'s
    /// company"), or renames the current one to a name typed. A refused name stays, saying why.
    fn name_company(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typed = self.onboarding.company_name.read(cx).text().trim().to_string();
        if let Some(company) = self.current_company() {
            if typed.is_empty() || typed == company.name {
                return true;
            }
            let path = company.path.clone();
            return match loomfox_core::project::rename_company(&path, &typed) {
                Ok(()) => {
                    self.reload(cx);
                    true
                },
                Err(error) => {
                    self.onboarding.message = Some((false, error));
                    cx.notify();
                    false
                },
            };
        }
        let name = chosen_company_name(&typed, &self.default_company_name(cx));
        let made = match self.make_company(&name) {
            Ok(path) => {
                // Setup's next steps work in this company right away: read here (first run only).
                self.reload_now(cx);
                if let Some(ix) = self.companies.iter().position(|company| company.path == path) {
                    self.select_company(ix, window, cx);
                }
                true
            },
            Err(error) => {
                self.onboarding.message = Some((false, error));
                false
            },
        };
        cx.notify();
        made
    }

    /// The company's lead: its top bot, a CEO first (`CompanyView::lead`, the rule channels use
    /// too). Structural, so a renamed role keeps its lead.
    pub(in crate::shell) fn ceo(&self) -> Option<(&crate::data::CompanyView, &crate::data::FoxView)> {
        let company = self.current_company()?;
        Some((company, company.lead(None)?))
    }

    /// The name the lead gets when [`Self::ensure_ceo`] hires one: the first suggested name no
    /// bot in the company has.
    fn lead_name_to_hire(&self) -> String {
        let taken: Vec<String> = self.current_company().map(|company| company.profiles.iter().map(|fox| fox.name.clone()).collect()).unwrap_or_default();
        crate::shell::molecules::foxes::suggested_name(&taken)
    }

    /// Hires the lead the entrepreneur's company starts with, unless it has one: a suggested
    /// name, in the suit, reporting to you, on the recommended agent.
    fn ensure_ceo(&mut self, cx: &mut Context<Self>) {
        if self.ceo().is_some() {
            return;
        }
        let name = self.lead_name_to_hire();
        let Some(company) = self.current_company() else { return };
        let agent = self.onboarding.status.as_ref().map(|status| status.recommended().to_string()).unwrap_or_default();
        let portrait = loomfox_core::fox::Portrait::from_bytes(crate::shell::molecules::portraits::SAMPLES[CEO_PORTRAIT].to_vec()).ok();
        let new = loomfox_core::fox::NewFox {
            name: name.clone(),
            role: CEO_ROLE.into(),
            reports_to: loomfox_core::fox::GOD.into(),
            agent,
            portrait,
            soul: loomfox_core::fox::soul_starter(&name),
            ..Default::default()
        };
        if let Err(error) = loomfox_core::fox::create_fox(&company.path, &new) {
            self.onboarding.message = Some((false, error));
        }
        // The steps after it talk to this lead at once: read here (first run only).
        self.reload_now(cx);
    }

    /// "Send to Reed": the brief, kept in the CEO's memory (`memories/brief.md`) until there is
    /// somewhere for it to work. Nothing runs. An empty brief sends nothing.
    pub(in crate::shell) fn send_brief(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.onboarding.brief.read(cx).text().trim().to_string();
        if text.is_empty() {
            return true;
        }
        let Some((company, fox)) = self.ceo() else { return true };
        let path = brief_path(&company.path, &fox.id);
        let result = std::fs::create_dir_all(path.parent().unwrap_or(&path))
            .and_then(|()| loomfox_core::write_atomic(&path, format!("# What we're building\n\n{text}\n").as_bytes()))
            .map_err(|error| format!("{}: {error}", path.display()));
        match result {
            Ok(()) => true,
            Err(error) => {
                self.onboarding.message = Some((false, error));
                cx.notify();
                false
            },
        }
    }

    /// The brief the CEO has, if one was sent.
    pub(in crate::shell) fn ceo_brief(&self) -> Option<String> {
        let (company, fox) = self.ceo()?;
        let text = loomfox_core::read_regular(&brief_path(&company.path, &fox.id))?;
        let body = text.lines().filter(|line| !line.starts_with('#')).collect::<Vec<_>>().join("\n");
        Some(body.trim().to_string()).filter(|body| !body.is_empty())
    }

    /// Whether agent `id` is connected: the loomfox command is linked (and the PATH line in, where
    /// Loomfox may add it), and the Loomfox skill is where the agent reads skills, if it has such a
    /// place.
    pub(in crate::shell) fn connected(&self, id: &str) -> bool {
        let Some(status) = &self.onboarding.status else { return false };
        let command = status.link == CliLink::Linked
            && (status.on_path == Some(true) || status.rc_has_block || status.rc.is_none());
        // An agent whose skills folder isn't set up yet (no row) has the skill once it was written.
        let skill = match Target::by_agent(id) {
            Some(target) => match status.skills.iter().find(|row| row.target == target) {
                Some(row) => !row.state.wants_install(),
                None => target.file(&status.skills_home).is_file(),
            },
            None => true,
        };
        command && skill
    }

    /// Connect: the loomfox command (and, while the agents step says so, its line in ~/.zshrc),
    /// then the Loomfox skill where agent `id` reads skills. The same actions as Settings › Setup.
    fn connect_agent(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(status) = self.onboarding.status.clone() else { return Err("Still checking this Mac.".into()) };
        let mut failed: Vec<String> = Vec::new();
        let failure = |message: &Option<(bool, String)>| match message {
            Some((false, error)) => Some(error.clone()),
            _ => None,
        };
        match status.link {
            CliLink::Linked => {},
            CliLink::Blocked => failed.push(format!(
                "{} is a file of your own, so Loomfox left it.",
                status.short(&status.bin.join("loomfox"))
            )),
            _ => {
                self.install_cli(cx);
                failed.extend(failure(&self.onboarding.message));
            },
        }
        // Only the startup file the agents step names (the one Settings › Setup uses).
        if status.on_path == Some(false) && status.rc.is_some() && !status.rc_has_block {
            self.add_rc_line(cx);
            failed.extend(failure(&self.onboarding.message));
        }
        // Where the agent reads skills, even when its folder isn't made yet (an agent just installed).
        if let Some(target) = Target::by_agent(id) {
            let wanted = match status.skills.iter().find(|row| row.target == target) {
                Some(row) => row.state.wants_install(),
                None => !target.file(&status.skills_home).is_file(),
            };
            if wanted {
                if let Err(error) = writes_allowed().and_then(|()| agent_skill::install(&status.skills_home, target, false)) {
                    failed.push(error);
                }
                if let Some(status) = &mut self.onboarding.status {
                    status.refresh_skills();
                }
                self.check_setup(cx);
            }
        }
        self.onboarding.message = None;
        failed.dedup();
        if failed.is_empty() { Ok(()) } else { Err(failed.join(" ")) }
    }

    /// Connect on one agent's row.
    fn connect_one(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.connect_agent(id, cx) {
            self.onboarding.message = Some((false, error));
        }
        cx.notify();
    }

    /// The agents installed but not connected yet.
    fn unconnected(&self) -> Vec<String> {
        let Some(status) = &self.onboarding.status else { return Vec::new() };
        status.found().filter(|agent| !self.connected(&agent.id)).map(|agent| agent.id.clone()).collect()
    }

    /// "Connect all and continue": every installed agent not connected yet. False (with the reason
    /// shown) when one didn't connect.
    fn connect_all(&mut self, cx: &mut Context<Self>) -> bool {
        let mut errors: Vec<String> = Vec::new();
        for id in self.unconnected() {
            if let Err(error) = self.connect_agent(&id, cx) {
                errors.push(error);
            }
        }
        errors.dedup();
        if errors.is_empty() {
            return true;
        }
        self.onboarding.message = Some((false, errors.join(" ")));
        cx.notify();
        false
    }

    /// "Install and connect": runs the install in its terminal; connects when it is found.
    fn install_and_connect(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.install_open = None;
        if !self.onboarding.connect_after.contains(&id) {
            self.onboarding.connect_after.push(id.clone());
        }
        self.start_install(id, window, cx);
    }

    /// An install from the agents step finished and the agent was found: connect it.
    pub(in crate::shell) fn installed_then_connect(&mut self, cx: &mut Context<Self>) {
        let ready: Vec<String> = self
            .onboarding
            .connect_after
            .iter()
            .filter(|id| {
                self.onboarding.status.as_ref().is_some_and(|status| status.found().any(|agent| &agent.id == *id))
            })
            .cloned()
            .collect();
        for id in ready {
            self.onboarding.connect_after.retain(|other| *other != id);
            self.connect_one(&id, cx);
        }
    }

    /// The coder's sources still checked.
    fn bring_chosen(&self) -> Vec<&BringSource> {
        let Some(status) = &self.onboarding.status else { return Vec::new() };
        status.bring.iter().enumerate().filter(|(ix, _)| !self.onboarding.bring_off.contains(ix)).map(|(_, source)| source).collect()
    }

    /// The skills step's button: "Bring in 48 skills and memory", or Continue with none checked.
    fn bring_label(&self) -> String {
        let chosen = self.bring_chosen();
        let skills: usize = chosen.iter().filter(|source| !source.memory).map(|source| source.items.len()).sum();
        let memory = chosen.iter().any(|source| source.memory);
        match (skills, memory) {
            (0, false) => "Continue".into(),
            (0, true) => "Bring in memory".into(),
            (n, false) => format!("Bring in {}", plural(n, "skill")),
            (n, true) => format!("Bring in {} and memory", plural(n, "skill")),
        }
    }

    /// Brings the checked sources into Loomfox's own folder, linked or copied.
    fn bring_now(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.onboarding.status.clone() else { return };
        let chosen: Vec<&BringSource> = status
            .bring
            .iter()
            .enumerate()
            .filter(|(ix, _)| !self.onboarding.bring_off.contains(ix))
            .map(|(_, source)| source)
            .collect();
        if chosen.is_empty() {
            return;
        }
        let summary = self.bring_label().trim_start_matches("Bring in ").to_string();
        let copy = self.onboarding.bring_copy;
        match writes_allowed().map(|()| bring_in(&status.skills_home, &chosen, copy)) {
            Ok((_, errors)) if errors.is_empty() => {
                self.onboarding.brought = Some(format!("{summary}, {}", if copy { "copied" } else { "linked" }));
            },
            Ok((_, errors)) => self.onboarding.message = Some((false, errors.join(" "))),
            Err(error) => self.onboarding.message = Some((false, error)),
        }
        cx.notify();
    }

    fn install_cli(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.onboarding.status.clone() else { return };
        let result = writes_allowed().and_then(|()| {
            let target = status.target.clone().ok_or("This build has no loomfox command to link.")?;
            setup::link_cli(&status.bin, &target)
        });
        self.onboarding.message = Some(match result {
            Ok(link) => (true, format!("Linked {}.", status.short(&link))),
            Err(error) => (false, error),
        });
        self.check_setup(cx);
        cx.notify();
    }

    fn add_rc_line(&mut self, cx: &mut Context<Self>) {
        self.onboarding.rc_confirm = false;
        self.onboarding.needs_focus = true;
        let Some(status) = self.onboarding.status.clone() else { return };
        let result = writes_allowed().and_then(|()| {
            let rc = status.rc.clone().ok_or("Your shell isn't zsh, bash or fish; add the line by hand.")?;
            setup::add_rc_block(&rc, &status.line)
        });
        self.onboarding.message = Some(match result {
            Ok(true) => (true, format!("Added the line to {}. New Terminal windows have it.", status.rc_name())),
            Ok(false) => (true, format!("{} already has it.", status.rc_name())),
            Err(error) => (false, error),
        });
        self.check_setup(cx);
        cx.notify();
    }

    /// Settings › Setup's Remove for the command: Loomfox's own link, then its block in the
    /// startup file.
    fn remove_cli(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.onboarding.status.clone() else { return };
        let result = writes_allowed().and_then(|()| {
            let mut done = Vec::new();
            if let Some(target) = &status.target
                && setup::unlink_cli(&status.bin, target)?
            {
                done.push(format!("removed {}", status.short(&status.bin.join("loomfox"))));
            }
            if let Some(rc) = &status.rc
                && setup::remove_rc_block(rc, &status.line)?
            {
                done.push(format!("took the line out of {}", status.rc_name()));
            }
            Ok(done)
        });
        self.onboarding.message = Some(match result {
            Ok(done) if done.is_empty() => (true, "Nothing of Loomfox's to remove.".into()),
            Ok(done) => (true, format!("Done: {}.", done.join(" and "))),
            Err(error) => (false, error),
        });
        self.check_setup(cx);
        cx.notify();
    }

    /// Settings › Setup's Remove for the skill: each copy Loomfox wrote and nobody changed.
    fn remove_skills(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.onboarding.status.clone() else { return };
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        for row in &status.skills {
            match writes_allowed().and_then(|()| agent_skill::remove(&status.skills_home, row.target)) {
                Ok(true) => removed.push(row.target.name),
                Ok(false) => {},
                Err(error) => failed.push(error),
            }
        }
        failed.dedup();
        self.onboarding.message = Some(match (removed.is_empty(), failed.is_empty()) {
            (_, false) => (false, failed.join(" ")),
            (false, true) => (true, format!("Removed the Loomfox skills for {}.", and_list(&removed))),
            (true, true) => (true, "Nothing of Loomfox's to remove.".into()),
        });
        self.check_setup(cx);
        cx.notify();
    }

    fn copy_path_line(&mut self, cx: &mut Context<Self>) {
        let Some(status) = &self.onboarding.status else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(status.line.clone()));
        crate::shell::atoms::changes::mark("setup-copy-line");
        cx.notify();
    }

    /// Installs or updates the skill in every folder that needs it; an edited copy only through
    /// `replace` (after its confirm). `only` retries one folder. The writes happen now; the sheet
    /// then plays their results row by row.
    fn install_skills(&mut self, replace: Option<Target>, cx: &mut Context<Self>) {
        self.install_skills_in(replace, None, cx);
    }

    fn install_skills_in(&mut self, replace: Option<Target>, only: Option<Target>, cx: &mut Context<Self>) {
        self.onboarding.replace_confirm = None;
        self.onboarding.needs_focus = true;
        let Some(status) = self.onboarding.status.clone() else { return };
        let mut rows = Vec::new();
        for row in &status.skills {
            if only.is_some_and(|only| only != row.target) {
                continue;
            }
            let wanted = match &row.state {
                SkillState::Missing | SkillState::Outdated(_) | SkillState::New(_) => replace.is_none() || replace == Some(row.target),
                SkillState::Edited => replace == Some(row.target),
                SkillState::Current | SkillState::Linked => false,
            };
            if !wanted {
                continue;
            }
            let outcome = match &row.state {
                SkillState::Outdated(old) => SkillOutcome::Updated(old.clone()),
                _ => SkillOutcome::Installed,
            };
            let result = writes_allowed()
                .and_then(|()| agent_skill::install(&status.skills_home, row.target, replace == Some(row.target)))
                .map(|_| outcome);
            rows.push((row.target.id, result));
        }
        // What happened shows on each row now, not in a paragraph under them.
        self.onboarding.message = None;
        // The rows' states from the disk now, so Update goes away with the write.
        if let Some(status) = &mut self.onboarding.status {
            status.refresh_skills();
        }
        if !rows.is_empty() {
            let generation = self.onboarding.skill_run.as_ref().map_or(0, |run| run.generation + 1);
            let run = SkillRun { started: Default::default(), at: loomfox_core::time::now_secs(), rows, generation };
            // From the click: the run starts at the next draw, and a window may draw late.
            let until = run.length() + Duration::from_millis(1500);
            self.onboarding.skill_run = Some(run);
            // Redraws while the rows play.
            cx.spawn(async move |this, cx| {
                let start = std::time::Instant::now();
                while start.elapsed() < until {
                    cx.background_executor().timer(Duration::from_millis(40)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
        self.check_setup(cx);
        cx.notify();
    }

    pub(in crate::shell) fn open_docs(&mut self, url: &'static str, cx: &mut Context<Self>) {
        // Checks never open the browser.
        if !cfg!(feature = "screenshot") {
            let _ = loomfox_core::platform::command("open").arg(url).spawn();
        }
        self.onboarding.message = Some((true, format!("Opened {url} in your browser.")));
        cx.notify();
    }
}

/// The setup record once the flow ends: its outcome, and the path and phone choices picked now,
/// else the ones picked before (the skipped steps are kept).
fn finished_record(old: SetupRecord, outcome: &str, path: Option<SetupPath>, phone: Option<PhoneChoice>) -> SetupRecord {
    SetupRecord {
        outcome: outcome.into(),
        skipped: old.skipped,
        path: path.map(|path| path.key().to_string()).or(old.path),
        phone: phone.map(|phone| phone.key().to_string()).or(old.phone),
    }
}

/// A button's click handler, boxed.
type ClickAction = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

/// What a button on an agent's row does.
type RowAction = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// Where the CEO keeps the brief from the CEO step.
pub(in crate::shell) fn brief_path(company: &Path, fox: &str) -> PathBuf {
    company.join("foxes").join(fox).join("memories").join(BRIEF_FILE)
}

// Drawing.
impl Shell {
    /// The full-window flow, over everything: the wordmark and "Set up later" along the top,
    /// then the step on the left (progress marks, title, its controls, Back and the step's
    /// button) and its illustration on the right, both centred.
    pub(in crate::shell) fn setup_overlay(&self, height: gpui::Pixels, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.onboarding.view_h.set(f32::from(height));
        if !self.onboarding.open {
            return None;
        }
        let kind = self.setup_kind();
        let detail = self.onboarding.detail.is_some();
        let body = match kind {
            NAME => self.name_body(theme, cx),
            COMPANY => self.company_body(theme, cx),
            PATH => self.path_body(theme, cx),
            AGENTS => self.agents_body(theme, cx),
            CEO => self.ceo_body(theme, cx),
            BRING => self.bring_body(theme, cx),
            PHONE => self.phone_body(theme, cx),
            CLI => self.detail_head("The loomfox command", "Agents and Terminal use it to list projects, start tasks and read status.", self.cli_body(theme, cx), theme),
            SKILLS => self.detail_head(
                "The Loomfox skills",
                "Two skills, written into each folder below: loomfox-cli teaches your agents the loomfox command, and loomfox-orchestration how to hand work to bots and report back by mail.",
                self.skills_body(theme, cx),
                theme,
            ),
            _ => self.done_body(theme, cx),
        };
        let message = self.onboarding.message.clone().map(|(ok, text)| {
            div()
                .text_sm()
                .text_color(if ok { theme.muted_foreground } else { theme.destructive })
                .child(text)
                .into_any_element()
        });
        // Each step comes in from the side the user went: from the right after Continue.
        let reduced = motion::reduced(cx);
        let direction = self.onboarding.direction;
        let content = div()
            .relative()
            .flex()
            .flex_col()
            .gap_6()
            .child(if kind == PHONE {
                // The phone step grows with its pairing code; in a small window its body scrolls
                // and the buttons under it stay in reach (the bar, the marks, the nav and gaps).
                let room = (self.onboarding.view_h.get() - 52.0 - 44.0 - 77.0 - 72.0).max(240.0);
                crate::ui::scroll_area::ScrollArea::new("setup-phone-body").max_h(px(room)).child(body).into_any_element()
            } else {
                body
            })
            .children(message)
            .child(self.setup_nav(kind, theme, cx))
            .with_animation(("setup-step", self.onboarding.generation), motion::enter(cx), move |this, t| {
                this.opacity(t).left(px(motion::slide(motion::STEP_SLIDE * direction, t, reduced)))
            });
        let width = match kind {
            NAME => NAME_W,
            PATH | PHONE => WIDE_W,
            _ => LEFT_W,
        };
        let left = div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap_6()
            .when(!detail, |this| this.child(self.progress_marks(theme, cx)))
            .child(content);
        let art = step_art(kind)
            .map(|(art, width, height)| illustrations::panel(art, width, height, Some(self.onboarding.generation), cx));
        let later = (kind != DONE && !detail).then(|| {
            probed(
                "setup-later",
                Button::new("setup-later", "Set up later")
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, window, cx| this.finish_setup("completed", window, cx))),
            )
        });
        // The wordmark and "Set up later"; the bar stays the flow's on Done too, so nothing
        // under it (the right panel's tab tooltips) reacts to a pointer resting there. It covers
        // the top bar, so the wordmark starts right of the window's buttons.
        let bar = div()
            .id("setup-later-slot")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(52.0))
            .pl(px(crate::shell::WINDOW_BUTTONS_END))
            .pr_6()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .occlude()
            .child(probed(
                "setup-wordmark",
                div().text_size(px(18.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child("loomfox"),
            ))
            .children(later);
        Some(
            div()
                .id("setup-overlay")
                .track_focus(&self.onboarding.focus)
                .capture_key_down(cx.listener(Self::setup_key))
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .occlude()
                .child(div().pt(px(52.0)).flex().items_center().gap(px(PANE_GAP)).child(left).children(art))
                .child(bar)
                .child(self.skip_dialog(cx))
                .child(self.rc_dialog(theme, cx))
                .child(self.replace_dialog(theme, cx))
                .into_any_element(),
        )
    }

    /// A step shown on its own (the command, the skill): its title and line over its body.
    fn detail_head(&self, title: &str, line: &str, body: AnyElement, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(title_line(title))
                    .child(div().text_color(theme.muted_foreground).child(line.to_string())),
            )
            .child(body)
            .into_any_element()
    }

    /// One mark per step, the current one wider and orange, done ones a dim orange; the marks
    /// ease between widths and colours. Clicking one goes there. Then "Step 2 of 6 · Your
    /// company" ("about two minutes" on the first).
    fn progress_marks(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let step = self.onboarding.step;
        let order = self.setup_order();
        let kind = order[step.min(order.len() - 1)];
        let playback = if motion::reduced(cx) { SpringPlayback::Completed } else { SpringPlayback::Running };
        let label = format!(
            "Step {} of {} · {}",
            step + 1,
            order.len(),
            if kind == NAME { "about two minutes" } else { STEPS[kind] }
        );
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-dot-", &bounds))
                    .children(order.into_iter().enumerate().map(|(ix, _)| {
                        let on = ix == step;
                        let rest = if ix < step { brand::fox_orange().opacity(0.4) } else { theme.border };
                        div()
                            .id(("setup-dot", ix))
                            .h(px(4.0))
                            .rounded_full()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| this.enter_step(ix, window, cx)))
                            .with_spring(
                                ("setup-dot-ease", ix),
                                SpringAnimation::new(motion::SPRING).to(on).playback(playback),
                                move |this, phase| {
                                    let t = phase.interpolate_clamped(0.0, 1.0);
                                    this.w(px(12.0 + 16.0 * t)).bg(Hsla::interpolate(rest, brand::fox_orange(), t))
                                },
                            )
                    })),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(label))
    }

    /// Back, then "Skip for now" where a step can wait, then the step's button (⌘↵).
    fn setup_nav(&self, kind: usize, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let detail = self.onboarding.detail.is_some();
        let back = (self.onboarding.step > 0 && !detail).then(|| {
            probed(
                "setup-back",
                Button::new("setup-back", "Back")
                    .variant(ButtonVariant::Ghost)
                    .leading(icon(ARROW_LEFT).size(px(14.0)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(|this, _, window, cx| this.setup_back(window, cx))),
            )
        });
        let ceo = self.ceo().map(|(_, fox)| fox.name.clone()).unwrap_or_else(|| self.lead_name_to_hire());
        let (primary, keys): (String, bool) = match kind {
            _ if detail => ("Done".into(), true),
            AGENTS if !self.unconnected().is_empty() => ("Connect all and continue".into(), true),
            CEO => (format!("Send to {ceo}"), false),
            BRING => (self.bring_label(), false),
            PHONE => match self.onboarding.phone {
                Some(PhoneChoice::ThisComputer) if self.phones.helper.busy == Some(Busy::Installing) => (t!("setup.phone_installing_button").into_owned(), false),
                Some(PhoneChoice::ThisComputer) if !self.helper_running() && self.phones.helper.error.is_some() => (t!("setup.phone_try_again").into_owned(), true),
                Some(PhoneChoice::ThisComputer) if !self.helper_running() => (t!("setup.phone_install").into_owned(), true),
                _ => ("Continue".into(), true),
            },
            DONE => match self.current_company() {
                Some(company) => (format!("Open {}", company.name), true),
                None => ("Open Loomfox".into(), true),
            },
            _ => ("Continue".into(), true),
        };
        let skip = (matches!(kind, COMPANY | CEO | BRING) && !detail).then(|| {
            probed(
                "setup-skip-step",
                Button::new("setup-skip-step", "Skip for now")
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, window, cx| this.setup_skip_step(window, cx))),
            )
        });
        let forward = div().flex().items_center().gap_2().children(skip).child(probed(
            "setup-continue",
            pill_button("setup-continue", primary, keys, cx.listener(|this, _, window, cx| this.setup_continue(window, cx))),
        ));
        div()
            .pt_2()
            .flex()
            .items_center()
            .justify_between()
            .child(div().flex().children(back))
            .child(forward)
    }

    /// Step 1: who the user is here (the Global Operations Director of a globe), their light (or
    /// a picture of their own), their name and their globe's.
    fn name_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hues = loomfox_core::globe_new::HUES.into_iter().enumerate().map(|(ix, hue)| {
            let on = self.onboarding.user_hue == hue && self.onboarding.user_picture.is_none();
            div()
                .id(("setup-you-hue", ix))
                .flex_none()
                .p(px(2.0))
                .rounded(px(9.0))
                .border_2()
                .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                .cursor_pointer()
                .hover(|style| style.border_color(if on { brand::fox_orange() } else { theme.border }))
                .child(crate::shell::atoms::starburst::starburst(hue, 28.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding.user_hue = hue;
                    this.onboarding.user_picture = None;
                    cx.notify();
                }))
        });
        let picker = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-you-hue-", &bounds))
                    .children(hues),
            )
            .child(div().ml(px(-8.0)).child(probed(
                "setup-you-upload",
                Button::new("setup-you-upload", "Upload a photo")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_user_picture(cx))),
            )));
        let slug = match self.active_globe() {
            Some(globe) => globe.account.clone(),
            None => {
                let taken = self.root.as_deref().map(loomfox_core::globe_new::taken).unwrap_or_default();
                loomfox_core::globe_new::slug(&self.chosen_globe_name(cx), &taken)
            },
        };
        // Word by word, so the line wraps like text with its starred words in bold.
        let words = "In Loomfox, your workspace is called a *globe,* and you are its *Global* *Operations* \
                     *Director.* Your companies, bots and what they remember all live in it.";
        let intro = div().flex().flex_wrap().gap_x(px(4.0)).text_color(theme.muted_foreground).children(
            words.split_whitespace().map(|word| match word.strip_prefix('*').and_then(|word| word.strip_suffix('*')) {
                Some(bold) => div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(bold.to_string()),
                None => div().child(word.to_string()),
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(div().flex().items_center().gap_4().child(self.flow_avatar(88.0)).child(picker))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_size(px(15.0)).text_color(theme.muted_foreground).child("Welcome to Loomfox."))
                    .child(headline("This globe is", "yours."))
                    .child(intro),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small_label("Your name", theme))
                    .child(probed("setup-you-name", self.onboarding.user_name.clone()))
                    .when(self.onboarding.name_from_mac, |this| {
                        this.child(div().text_sm().text_color(theme.muted_foreground).child(
                            "We filled this in from your Mac account. Type over it to change it.",
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small_label("Your globe", theme))
                    .child(probed("setup-globe-name", self.onboarding.globe_name.clone()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · you can make more globes later", self.globe_folder_text(&slug))),
                    ),
            )
            .into_any_element()
    }

    /// Step 2: the company's name, its initials following what is typed.
    fn company_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let fallback = match self.current_company() {
            Some(company) => company.name.clone(),
            None => self.default_company_name(cx),
        };
        let typed = self.onboarding.company_name.read(cx).text().trim().to_string();
        let shown = if typed.is_empty() { fallback.clone() } else { typed };
        let tile = div()
            .flex_none()
            .size(px(36.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(theme.foreground)
            .text_color(brand::ink())
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(initials(&shown));
        div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(headline("Name your", "company."))
                    .child(div().text_size(px(15.0)).text_color(theme.muted_foreground).child(format!(
                        "Your AI bots belong to it. No name yet? Skip for now and we’ll call it “{fallback}”."
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small_label("Company name", theme))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .px_4()
                            .py_3()
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(brand::panel_raised())
                            .child(tile)
                            .child(div().flex_1().min_w_0().child(probed("setup-company-name", self.onboarding.company_name.clone()))),
                    )
                    .child(div().text_sm().text_color(theme.muted_foreground).child("You can rename it any time.")),
            )
            .into_any_element()
    }

    /// Step 3: the user's light and name, then the two path cards.
    fn path_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let title = match self.first_name(cx) {
            Some(first) => headline("Nice to meet you,", &format!("{first}.")),
            None => headline("Nice to meet", "you."),
        };
        let cards = div()
            .flex()
            .gap_4()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-path-", &bounds))
            .children(SetupPath::ALL.into_iter().enumerate().map(|(ix, path)| self.path_card(ix, path, theme, cx)));
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div().flex().items_center().gap_5().child(self.flow_avatar(64.0)).child(
                    div().flex().flex_col().gap(px(6.0)).child(title).child(
                        div()
                            .text_size(px(15.0))
                            .text_color(theme.muted_foreground)
                            .child("How will you use Loomfox? You can switch any time from the top bar."),
                    ),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(small_label("What brings you here?", theme))
                    .child(cards),
            )
            .into_any_element()
    }

    /// A path card: its illustration, what it means, and a check that springs in when picked.
    /// Hover lifts it 2px with a shadow; a press sinks the art a little.
    fn path_card(&self, ix: usize, path: SetupPath, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.onboarding.path == Some(path);
        let hovered = self.onboarding.path_hover == Some(ix);
        let playback = if motion::reduced(cx) { SpringPlayback::Completed } else { SpringPlayback::Running };
        let group = SharedString::from(format!("setup-path-card-{ix}"));
        let art_w = CARD_W - 18.0;
        let check = div()
            .absolute()
            .top(px(14.0))
            .right(px(14.0))
            .size(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .with_spring(
                ("setup-path-check", ix),
                SpringAnimation::new(motion::SPRING).to(selected).playback(playback),
                |this, phase| {
                    let t = phase.interpolate_clamped(0.0, 1.0);
                    this.child(
                        div()
                            .size(px(24.0 * t))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(brand::fox_orange())
                            .opacity(t)
                            .child(icon(CHECK).size(px(14.0 * t)).text_color(brand::ink())),
                    )
                },
            );
        div()
            .id(("setup-path", ix))
            .group(group.clone())
            .relative()
            .w(px(CARD_W))
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(if selected { brand::fox_orange() } else { theme.border })
            .bg(brand::panel_raised())
            .cursor_pointer()
            .active(|style| style.bg(brand::panel()))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let now = if *hovered { Some(ix) } else { this.onboarding.path_hover.filter(|at| *at != ix) };
                if now != this.onboarding.path_hover {
                    this.onboarding.path_hover = now;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.choose_path(path, cx);
                window.focus(&this.onboarding.focus, cx);
            }))
            .child(
                div()
                    .id(("setup-path-art", ix))
                    .p(px(8.0))
                    // Pressed: the art sinks about 3%, GPUI's stand-in for a 0.97 scale.
                    .group_active(group, |style| style.p(px(11.0)))
                    .child(illustrations::panel(path.art(), art_w, PATH_ART_H, None, cx)),
            )
            .child(
                div()
                    .px_4()
                    .pt_1()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(path.title()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(path.line())),
            )
            .child(check)
            .with_spring(
                ("setup-path-lift", ix),
                SpringAnimation::new(motion::SPRING).to(hovered).playback(playback),
                move |this, phase| {
                    let t = phase.interpolate_clamped(0.0, 1.0);
                    let mut shadows = vec![BoxShadow {
                        color: hsla(0.0, 0.0, 0.0, 0.45 * t),
                        offset: point(px(0.0), px(8.0 * t)),
                        blur_radius: px(20.0 * t),
                        spread_radius: px(0.0),
                        inset: false,
                    }];
                    if selected {
                        shadows.push(BoxShadow {
                            color: brand::fox_orange().opacity(0.3),
                            offset: point(px(0.0), px(0.0)),
                            blur_radius: px(0.0),
                            spread_radius: px(3.0),
                            inset: false,
                        });
                    }
                    this.top(px(-motion::LIFT * t)).shadow(shadows)
                },
            )
            .into_any_element()
    }

    /// The phone step: how the user reaches this computer from a phone or another computer.
    /// Three cards with nothing picked; under them what the pick means, and for This computer
    /// the helper's install, then how a phone reaches it and a code to pair one.
    fn phone_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let running = self.onboarding.phone == Some(PhoneChoice::ThisComputer) && self.helper_running();
        let cards = div()
            .flex()
            .gap_4()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-phone-", &bounds))
            .children(PhoneChoice::ALL.into_iter().enumerate().map(|(ix, choice)| self.phone_card(ix, choice, theme, cx)));
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(headline(&t!("setup.phone_lead"), &t!("setup.phone_accent")))
                    // Once the helper runs, the line gives way to its pairing.
                    .when(!running, |head| head.child(div().text_size(px(15.0)).text_color(theme.muted_foreground).child(t!("setup.phone_line").into_owned()))),
            )
            .child(cards)
            .children(self.phone_choice_detail(self.onboarding.phone, theme, cx))
            .into_any_element()
    }

    /// A phone step card: its icon, what it means, and the check of the one picked.
    fn phone_card(&self, ix: usize, choice: PhoneChoice, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.onboarding.phone == Some(choice);
        let locked = self.phones.helper.busy == Some(Busy::Installing);
        let compact = self.onboarding.phone == Some(PhoneChoice::ThisComputer) && self.helper_running();
        let playback = if motion::reduced(cx) { SpringPlayback::Completed } else { SpringPlayback::Running };
        let (glyph, title, line) = match choice {
            PhoneChoice::Cloud => (crate::tokens::icons::CLOUD, t!("setup.phone_cloud"), t!("setup.phone_cloud_line")),
            PhoneChoice::ThisComputer => (crate::tokens::icons::MONITOR, t!("setup.phone_this"), t!("setup.phone_this_line")),
            PhoneChoice::NotNow => (crate::tokens::icons::CLOCK, t!("setup.phone_later"), t!("setup.phone_later_line")),
        };
        let check = div().absolute().top(px(14.0)).right(px(14.0)).size(px(24.0)).flex().items_center().justify_center().with_spring(
            ("setup-phone-check", ix),
            SpringAnimation::new(motion::SPRING).to(selected).playback(playback),
            |this, phase| {
                let t = phase.interpolate_clamped(0.0, 1.0);
                this.child(
                    div()
                        .size(px(24.0 * t))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(brand::fox_orange())
                        .opacity(t)
                        .child(icon(CHECK).size(px(14.0 * t)).text_color(brand::ink())),
                )
            },
        );
        div()
            .id(("setup-phone", ix))
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p_4()
            .rounded(px(10.0))
            .border_1()
            .border_color(if selected { brand::fox_orange() } else { theme.border })
            .bg(brand::panel_raised())
            .when(!locked, |card| card.cursor_pointer().hover(|style| style.bg(brand::panel())))
            .when(locked && !selected, |card| card.opacity(0.5))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.choose_phone(choice, cx);
                window.focus(&this.onboarding.focus, cx);
            }))
            .child(
                div()
                    .size(px(36.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph).size(px(18.0)).text_color(theme.muted_foreground)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pr(px(28.0))
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(title.into_owned()))
                    // Once the helper runs, the cards fold to their titles so its pairing fits.
                    .when(!compact, |text| text.child(div().text_sm().text_color(theme.muted_foreground).child(line.into_owned()))),
            )
            .child(check)
            .into_any_element()
    }

    /// Step 4: one row per agent (Connected, Connect, Install with its panel, or Installing…),
    /// the rest folded under More agents, and the line saying what Connect writes.
    fn agents_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let head = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(title_line("Connect your agents"))
            .child(div().text_color(theme.muted_foreground).child(
                "Connecting teaches an agent the Loomfox skills (loomfox-cli and loomfox-orchestration), so your bots can run on it, take tasks and report back.",
            ));
        let Some(status) = &self.onboarding.status else {
            return div().flex().flex_col().gap_5().child(head).child(checking(theme)).into_any_element();
        };
        let recommended = status.recommended();
        // Installed agents and the recommended one; the rest wait under More agents.
        let (shown, more): (Vec<&AgentFound>, Vec<&AgentFound>) =
            status.agents.iter().partition(|agent| agent.path.is_some() || agent.id == recommended);
        let mut rows: Vec<AnyElement> = shown.iter().map(|agent| self.agent_row(agent, recommended, theme, cx)).collect();
        if self.onboarding.agents_more {
            rows.extend(more.iter().map(|agent| self.agent_row(agent, recommended, theme, cx)));
        }
        let list = div()
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .children(rows.into_iter().enumerate().map(|(ix, row)| {
                div().when(ix > 0, |this| this.border_t_1().border_color(theme.border)).child(row)
            }));
        let mono = |text: String| div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.foreground).child(text);
        // The startup file named is the one Connect writes to; with none found, Settings › Setup
        // has the PATH line.
        let rc = status.rc.as_ref().map(|_| status.rc_name());
        let consent = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(icon(TERMINAL).size(px(16.0)).flex_none().text_color(theme.muted_foreground))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(4.0))
                    .child("Connecting also adds the")
                    .child(mono("loomfox".into()))
                    .map(|this| match rc {
                        Some(rc) => this
                            .child("command and one line to")
                            .child(div().flex().child(mono(rc)).child("."))
                            .child("Undo in Settings › Setup."),
                        None => this.child("command. Put it on your PATH, or undo, in Settings › Setup."),
                    }),
            );
        let more_button = (!more.is_empty()).then(|| {
            let open = self.onboarding.agents_more;
            let names: Vec<&str> = more.iter().take(3).map(|agent| agent.name.as_str()).collect();
            let rest = more.len().saturating_sub(names.len());
            let line =
                if rest > 0 { format!("{} and {rest} more", names.join(", ")) } else { names.join(", ") };
            div()
                .id("setup-more-agents")
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .text_sm()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.onboarding.agents_more = !this.onboarding.agents_more;
                    cx.notify();
                }))
                .child(icon(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }).size(px(14.0)).text_color(theme.muted_foreground))
                .child(div().font_weight(FontWeight::MEDIUM).child("More agents"))
                .child(div().text_color(theme.muted_foreground).child(line))
        });
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head)
            .child(
                crate::ui::scroll_area::ScrollArea::new("setup-agents")
                    // Room for the Install panel under it while one is open.
                    .max_h(px(if self.onboarding.install_open.is_some() { 230.0 } else { 320.0 }))
                    .child(div().pr_5().child(list)),
            )
            .children(self.install_panel(theme, cx))
            .child(consent)
            .children(more_button.map(|button| probed("setup-more-agents", button)))
            .into_any_element()
    }

    /// One agent's row on the agents step, with its install panel when open.
    fn agent_row(&self, agent: &AgentFound, recommended: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = agent.id.clone();
        let installed = agent.path.is_some();
        let run = self.install.runs.get(&agent.id).map(|run| run.state.clone());
        let installing = matches!(run, Some(RunState::Running | RunState::Checking));
        let sub: (String, Hsla) = if installing {
            ("Installing…".into(), brand::apricot())
        } else if installed {
            let version = agent.version.clone().unwrap_or_else(|| "Installed".into());
            if agent.id == recommended {
                (format!("{version} · Recommended"), brand::apricot())
            } else if Target::by_agent(&agent.id).is_none() {
                // No skills folder to teach: the command is how it works with Loomfox.
                (format!("{version} · Uses the loomfox command"), theme.muted_foreground)
            } else {
                (version, theme.muted_foreground)
            }
        } else if matches!(run, Some(RunState::Failed)) {
            ("The install didn't finish".into(), theme.destructive)
        } else {
            ("Not installed".into(), theme.muted_foreground)
        };
        let probe = format!("setup-agent-{}", agent.id);
        let small = |label: &'static str, probe: String, cx: &mut Context<Self>, run: RowAction| {
            probed(
                probe.clone(),
                Button::new(SharedString::from(probe), label)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))),
            )
        };
        let action: Option<AnyElement> = if installing {
            None
        } else if installed && self.connected(&agent.id) {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(icon(CHECK).size(px(15.0)).text_color(brand::success()))
                    .child("Connected")
                    .into_any_element(),
            )
        } else if installed {
            let id = id.clone();
            Some(small("Connect", format!("setup-connect-{}", agent.id), cx, Box::new(move |this, _, cx| this.connect_one(&id, cx))))
        } else if self.onboarding.install_open.as_deref() == Some(agent.id.as_str()) {
            None
        } else if catalog::install_method(&agent.id).is_some() {
            let id = id.clone();
            Some(small(
                "Install",
                format!("setup-install-{}", agent.id),
                cx,
                Box::new(move |this, _, cx| {
                    this.onboarding.install_open = Some(id.clone());
                    if this.install.tools.is_none() {
                        this.check_install_tools(cx);
                    }
                    cx.notify();
                }),
            ))
        } else {
            catalog::docs_url(&agent.id).map(|url| {
                small("How to install", format!("setup-docs-{}", agent.id), cx, Box::new(move |this, _, cx| this.open_docs(url, cx)))
            })
        };
        let row = div()
            .h(px(56.0))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap_3()
            .child(agent_mark(&agent.id, &agent.name, 32.0).when(!installed, |this| this.opacity(0.7)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(agent.name.clone()))
                    .child(div().truncate().text_xs().text_color(sub.1).child(sub.0)),
            )
            .children(action);
        div()
            .flex()
            .flex_col()
            .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(&probe, &bounds))
            .child(row)
            .into_any_element()
    }

    /// The open Install panel under the agents: the exact command, what it needs, Install and
    /// connect.
    fn install_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.onboarding.install_open.clone()?;
        let status = self.onboarding.status.as_ref()?;
        let agent = status.agents.iter().find(|agent| agent.id == id)?;
        catalog::install_method(&agent.id).map(|method| {
                // What the command needs first, and whether this Mac has it.
                let needs = method.needs.map(|needs| {
                    let found = self.install.tools.as_ref().is_some_and(|tools| tools.get(needs.program()) == Some(&true));
                    (needs, found)
                });
                let note = match needs {
                    Some((catalog::Needs::Homebrew, true)) => "Uses Homebrew, found on this Mac".to_string(),
                    Some((catalog::Needs::Node, true)) => "Uses npm, found on this Mac".to_string(),
                    Some((catalog::Needs::Homebrew, false)) => "Needs Homebrew first (brew.sh)".to_string(),
                    Some((catalog::Needs::Node, false)) => "Needs Node.js first (nodejs.org)".to_string(),
                    None => String::new(),
                };
                let runnable = needs.is_none_or(|(_, found)| found);
                let run_id = id.clone();
                div()
                    .w_full()
                    .mr_2()
                    .p(px(14.0))
                    .rounded(px(10.0))
                    .bg(brand::panel_raised())
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Install {}", agent.name)))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(format!(
                        "Loomfox runs this in a terminal you can watch, then connects {}.",
                        agent.name
                    )))
                    .child(div().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(format!("$ {}", method.command)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().text_xs().text_color(theme.muted_foreground).child(note))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(probed(
                                        "setup-install-cancel",
                                        Button::new("setup-install-cancel", "Cancel")
                                            .variant(ButtonVariant::Ghost)
                                            .size(ButtonSize::Sm)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.onboarding.install_open = None;
                                                cx.notify();
                                            })),
                                    ))
                                    .when(runnable, |this| this.child(probed(
                                        "setup-install-run",
                                        pill_button(
                                            "setup-install-run",
                                            "Install and connect".into(),
                                            false,
                                            cx.listener(move |this, _, window, cx| {
                                                this.install_and_connect(run_id.clone(), window, cx)
                                            }),
                                        ),
                                    ))),
                            ),
                    )
            })
            .map(|panel| probed("setup-install-panel", panel))
    }

    /// Step 5, entrepreneur: the CEO, and what the user is building.
    fn ceo_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (name, portrait, agent, role) = match self.ceo() {
            Some((_, fox)) => (
                fox.name.clone(),
                fox.portrait.clone(),
                fox.agent.clone(),
                fox.role.clone().filter(|role| !role.trim().is_empty()).unwrap_or_else(|| CEO_ROLE.into()),
            ),
            None => (self.lead_name_to_hire(), None, String::new(), CEO_ROLE.to_string()),
        };
        // The agent it runs on (the one it would be hired on, before it is), named by the registry.
        let status = self.onboarding.status.as_ref();
        let agent = if agent.is_empty() { status.map(|status| status.recommended().to_string()).unwrap_or_default() } else { agent };
        let agent_name = status
            .and_then(|status| status.agents.iter().find(|found| found.id == agent).map(|found| found.name.clone()))
            .unwrap_or_else(|| self.agent_label(&agent));
        let face = match &portrait {
            Some(path) => crate::shell::molecules::foxes::fox_avatar(&name, Some(path), 72.0),
            None => gpui::img(crate::shell::molecules::portraits::sample_image(CEO_PORTRAIT))
                .flex_none()
                .size(px(72.0))
                .rounded(px(8.0))
                .into_any_element(),
        };
        let chips = BRIEF_IDEAS.iter().enumerate().map(|(ix, (label, text))| {
            let text = *text;
            div()
                .id(("setup-brief-idea", ix))
                .px_3()
                .py(px(6.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_sm()
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding.brief.update(cx, |input, cx| input.prefill(text, cx));
                    cx.notify();
                }))
                .child(*label)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .child(
                div().flex().items_center().gap_4().child(face).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(headline(&format!("Meet {name},"), &format!("your {role}.")))
                        .child(div().text_xs().text_color(brand::apricot()).child(format!(
                            "{role} · reports to {} · runs on {agent_name}",
                            self.first_name(cx).unwrap_or_else(|| "you".into())
                        ))),
                ),
            )
            .child(div().text_size(px(15.0)).text_color(theme.muted_foreground).child(format!(
                "{name} already works here. Tell {name} what you’re building, and {name} will put together a team for you. Nobody is hired until you approve."
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("What are you building?"))
                    .child(probed("setup-brief", self.onboarding.brief.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-brief-idea-", &bounds))
                            .children(chips),
                    ),
            )
            .into_any_element()
    }

    /// Step 5, coder: the skills and memory found on this Mac, each checked, linked or copied.
    fn bring_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let head = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(title_line("Bring your skills and memory"))
            .child(div().text_color(theme.muted_foreground).child(
                "We found these on this Mac. Every agent you run in Loomfox gets them, and your originals stay where they are.",
            ));
        let Some(status) = &self.onboarding.status else {
            return div().flex().flex_col().gap_5().child(head).child(checking(theme)).into_any_element();
        };
        let rows = status.bring.iter().enumerate().map(|(ix, source)| {
            let on = !self.onboarding.bring_off.contains(&ix);
            let lead = if source.agent.is_empty() {
                div()
                    .flex_none()
                    .size(px(30.0))
                    .rounded(px(6.0))
                    .bg(theme.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(FOLDER).size(px(16.0)).text_color(theme.foreground))
                    .into_any_element()
            } else {
                agent_mark(source.agent, source.title, 30.0).into_any_element()
            };
            let toggle = move |this: &mut Self, cx: &mut Context<Self>| {
                if let Some(at) = this.onboarding.bring_off.iter().position(|off| *off == ix) {
                    this.onboarding.bring_off.remove(at);
                } else {
                    this.onboarding.bring_off.push(ix);
                }
                cx.notify();
            };
            div()
                .id(("setup-bring", ix))
                .px(px(14.0))
                .py_3()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .when(ix > 0, |this| this.border_t_1().border_color(theme.border))
                .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
                .child(Checkbox::new(("setup-bring-check", ix), on))
                .child(lead)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().font_weight(FontWeight::MEDIUM).child(source.title))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                .text_color(theme.muted_foreground)
                                .child(source.shown.clone()),
                        ),
                )
                .child(div().flex_none().text_sm().text_color(theme.muted_foreground).child(source.count()))
                .into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        let copy = self.onboarding.bring_copy;
        let segment = |label: &'static str, on: bool, value: bool, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("setup-bring-{}", label.to_lowercase())))
                .px_3()
                .py(px(5.0))
                .rounded(px(6.0))
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(on, |this| this.bg(theme.accent))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding.bring_copy = value;
                    cx.notify();
                }))
                .child(label)
        };
        let modes = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .p(px(3.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-bring-mode-", &bounds))
                    .child(segment("Link", !copy, false, cx))
                    .child(segment("Copy", copy, true, cx)),
            )
            .child(div().flex_1().min_w_0().text_sm().text_color(theme.muted_foreground).child(if copy {
                "Copies are Loomfox’s own; edits to the originals won’t carry over."
            } else {
                "Recommended. Linked skills stay in sync when you update the originals."
            }));
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-bring-", &bounds))
                    .children(rows),
            )
            .child(modes)
            .into_any_element()
    }

    fn cli_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = &self.onboarding.status else { return checking(theme) };
        let link = status.short(&status.bin.join("loomfox"));
        // 1. The link.
        let (done, text, action): (bool, String, Option<AnyElement>) = match &status.link {
            CliLink::Linked => (true, format!("{link} links to this app's command."), None),
            CliLink::Blocked => (
                false,
                format!("{link} is a file of your own, so Loomfox leaves it. Remove it to use Loomfox's command."),
                None,
            ),
            other => {
                let (text, label) = match other {
                    CliLink::Stale(to) => {
                        (format!("{link} links to an older Loomfox ({}).", status.short(to)), "Repair command")
                    },
                    _ => (
                        format!("Links {link} to the command inside Loomfox, so updates carry it along."),
                        "Install command",
                    ),
                };
                let button = probed(
                    "setup-install-cli",
                    Button::new("setup-install-cli", label)
                        .disabled(status.target.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.install_cli(cx)))
                        .into_any_element(),
                );
                (false, text, Some(button))
            },
        };
        let mut items = vec![check_row("Command", done, text, action, theme)];
        // 2. The PATH, as the login shell has it.
        let shell =
            Path::new(&status.shell).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        let bin = status.short(&status.bin);
        match status.on_path {
            Some(true) => items.push(check_row("PATH", true, format!("{bin} is on {shell}'s PATH."), None, theme)),
            None => items.push(check_row(
                "PATH",
                false,
                format!("{shell} didn't answer within {} seconds.", setup::SHELL_TIMEOUT.as_secs()),
                None,
                theme,
            )),
            Some(false) => {
                let rc = status.rc_name();
                let add = status.rc.is_some().then(|| {
                    probed(
                        "setup-add-rc",
                        Button::new("setup-add-rc", SharedString::from(format!("Add to {rc}")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding.rc_confirm = true;
                                cx.notify();
                            }))
                            .into_any_element(),
                    )
                });
                items.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(check_row(
                            "PATH",
                            false,
                            if status.rc_has_block {
                                format!("{rc} has Loomfox's line, but {shell} doesn't see {bin} yet.")
                            } else {
                                format!("{bin} isn't on {shell}'s PATH. Add this line to {rc}:")
                            },
                            None,
                            theme,
                        ))
                        // The line on its own row, its buttons under it, so nothing runs past
                        // the column.
                        .child(
                            div()
                                .ml(px(28.0))
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap_2()
                                .child(code_line(&status.line, theme))
                                .child(div().flex().flex_wrap().items_center().gap_2().child(probed(
                                    "setup-copy-line",
                                    Button::new(
                                        "setup-copy-line",
                                        crate::shell::atoms::changes::confirm_label("setup-copy-line", "Copy line", "Copied ✓", cx),
                                    )
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .leading(icon(COPY).size(px(13.0)).text_color(theme.muted_foreground))
                                    .on_click(cx.listener(|this, _, _, cx| this.copy_path_line(cx))),
                                ))
                                .children(add.filter(|_| !status.rc_has_block))),
                        )
                        .into_any_element(),
                );
            },
        }
        // 3. A new shell runs it.
        let verified = match &status.verified {
            Some(verified) => check_row(
                "Check",
                true,
                format!("loomfox status: Loomfox {} at {}.", verified.version, status.short(&verified.path)),
                None,
                theme,
            ),
            None => check_row(
                "Check",
                false,
                if status.cli_done() {
                    "A new shell couldn't run loomfox status.".into()
                } else {
                    "Runs loomfox status in a new shell once the steps above are done.".into()
                },
                None,
                theme,
            ),
        };
        items.push(verified);
        items.push(
            div()
                .ml(px(28.0))
                .child(probed(
                    "setup-recheck",
                    Button::new("setup-recheck", if self.onboarding.checking { "Checking…" } else { "Check again" })
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .leading(icon(TERMINAL).size(px(13.0)).text_color(theme.muted_foreground))
                        .on_click(cx.listener(|this, _, _, cx| this.check_setup(cx))),
                ))
                .into_any_element(),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-cli-row-", &bounds))
            .children(items)
            .into_any_element()
    }

    fn skills_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = &self.onboarding.status else { return checking(theme) };
        let build = agent_skill::version();
        let version = short_version(&build);
        let reduced = motion::reduced(cx);
        let run = self.onboarding.skill_run.as_ref();
        let elapsed = run.map(SkillRun::elapsed).unwrap_or_default();
        let playing = run.is_some_and(|run| elapsed < run.length());
        let now = loomfox_core::time::now_secs();
        let skill_names = agent_skill::SKILLS.map(|skill| skill.name).join(", ");
        let rows = status.skills.iter().map(|row| {
            let id = row.target.id;
            let phase = run.and_then(|run| run.phase(id, elapsed, reduced));
            let generation = run.map_or(0, |run| run.generation);
            // The icon: dim while waiting, the spinner while its write plays, then the result.
            let (word, lead): (&str, AnyElement) = match &phase {
                Some(RowPhase::Pending) => ("pending", crate::shell::status_icon(loomfox_agents::SessionStatus::Idle, format!("skill-{id}"), cx)),
                Some(RowPhase::Installing) => ("installing", crate::shell::status_icon(loomfox_agents::SessionStatus::Working, format!("skill-{id}"), cx)),
                Some(RowPhase::Done(Ok(_))) => ("installed", appear_check(format!("skill-done-{id}-{generation}"), reduced)),
                Some(RowPhase::Done(Err(_))) => ("failed", crate::shell::status_icon(loomfox_agents::SessionStatus::Failed, format!("skill-{id}"), cx)),
                None => match &row.state {
                    SkillState::Current | SkillState::Linked => ("current", icon(CIRCLE_CHECK).size(px(14.0)).text_color(brand::ready()).into_any_element()),
                    _ => ("waiting", crate::shell::status_icon(loomfox_agents::SessionStatus::Idle, format!("skill-{id}"), cx)),
                },
            };
            let (text, failed): (String, bool) = match &phase {
                Some(RowPhase::Pending) => ("Waiting".into(), false),
                Some(RowPhase::Installing) => ("Installing…".into(), false),
                Some(RowPhase::Done(Ok(SkillOutcome::Installed))) => (format!("Installed {}", loomfox_core::time::ago(run.map_or(now, |run| run.at), now)), false),
                Some(RowPhase::Done(Ok(SkillOutcome::Updated(old)))) => {
                    (format!("{} · {}", updated_text(old, &build), loomfox_core::time::ago(run.map_or(now, |run| run.at), now)), false)
                },
                Some(RowPhase::Done(Err(_))) => ("Couldn't install".into(), true),
                None => (
                    match &row.state {
                        SkillState::Missing => "Not installed".to_string(),
                        SkillState::Current => "Up to date".to_string(),
                        SkillState::Outdated(old) => ready_text(old, &build),
                        SkillState::New(names) => format!("{} · {}", agent_skill::new_label(names), names.join(", ")),
                        SkillState::Edited => {
                            let (theirs, ours) = row.diff.unwrap_or_default();
                            format!("Edited by you · left alone ({theirs} lines of yours, {ours} of this version's differ)")
                        },
                        SkillState::Linked => "Linked elsewhere · left alone".to_string(),
                    },
                    false,
                ),
            };
            if let SkillState::New(_) = &row.state {
                crate::probe::record(format!("setup-skill-new-{id}"), gpui::Bounds::default());
            }
            crate::probe::record(format!("setup-skill-state-{id}-{word}"), gpui::Bounds::default());
            let target = row.target;
            let action = if matches!(row.state, SkillState::Edited) && phase.is_none() {
                Some(probed(
                    format!("setup-replace-{id}"),
                    Button::new(SharedString::from(format!("setup-replace-{id}")), "Replace…")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.onboarding.replace_confirm = Some(target);
                            cx.notify();
                        }))
                        .into_any_element(),
                ))
            } else if failed && !playing {
                Some(probed(
                    format!("setup-retry-{id}"),
                    Button::new(SharedString::from(format!("setup-retry-{id}")), "Retry")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| this.install_skills_in(None, Some(target), cx)))
                        .into_any_element(),
                ))
            } else {
                None
            };
            let folder = status.short(&row.target.root(&status.skills_home));
            let files: Vec<String> =
                agent_skill::SKILLS.into_iter().map(|skill| status.short(&row.target.file_of(&status.skills_home, skill))).collect();
            let logo = agent_mark(row.target.agents.first().copied().unwrap_or(id), row.target.name, 16.0);
            let current = matches!(row.state, SkillState::Current) && phase.is_none();
            let root = row.target.root(&status.skills_home);
            let line = div()
                .id(SharedString::from(format!("setup-skill-{id}")))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .py(px(6.0))
                .cursor_pointer()
                // Shows the folder in Finder; checks never open it.
                .on_click(move |_, _, _| {
                    if !cfg!(feature = "screenshot") {
                        let _ = loomfox_core::platform::command("open").arg(&root).spawn();
                    }
                })
                .child(div().flex_none().w(px(16.0)).flex().justify_center().child(lead))
                .child(div().flex_none().child(logo))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(row.target.name))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(if failed { theme.destructive } else { theme.muted_foreground })
                                        .child(text),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                .text_xs()
                                .text_color(if failed { theme.destructive } else { theme.muted_foreground.opacity(0.8) })
                                .child(match &phase {
                                    // Why, with the home folder as ~ (the full path is in the tooltip).
                                    Some(RowPhase::Done(Err(error))) => plain_error(error, &status.home),
                                    _ => format!("{folder} · {skill_names}"),
                                }),
                        ),
                )
                .when(current, |line| {
                    line.child(
                        div().flex_none().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_xs().text_color(theme.muted_foreground).child(version.clone()),
                    )
                })
                .children(action.map(|action| div().flex_none().child(action)));
            let tip = match &phase {
                Some(RowPhase::Done(Err(error))) => {
                    format!("{}\n\n{}", error.replace(&status.home.display().to_string(), "~"), files.join("\n"))
                },
                _ => format!("{}\nBuild {build}. Click to show the folder in Finder.", files.join("\n")),
            };
            Tooltip::new(SharedString::from(format!("setup-skill-tip-{id}")), tip).trigger(line).into_any_element()
        });
        let label = if status.skill_new() {
            "Install"
        } else if status.skill_update() {
            "Update skills"
        } else {
            "Install skills"
        };
        // Rows whose last write failed have their own Retry.
        let failed_last = |id: &str| run.is_some_and(|run| run.rows.iter().any(|(row, result)| *row == id && result.is_err()));
        let needs_install = !playing && status.skills.iter().any(|row| row.state.wants_install() && !failed_last(row.target.id));
        // After the last row: one line for the whole sheet.
        let done = status.skills.iter().filter(|row| {
            matches!(row.state, SkillState::Current | SkillState::Linked)
                || run.is_some_and(|run| run.rows.iter().any(|(id, result)| *id == row.target.id && result.is_ok()))
        });
        let done = done.count();
        let summary = (!playing && done > 0 && !needs_install).then(|| {
            let skills = agent_skill::SKILLS.len();
            let text = format!("{skills} skills installed for {done} {}.", if done == 1 { "agent" } else { "agents" });
            let line = div().text_sm().text_color(theme.muted_foreground).child(text);
            let line = match run {
                Some(run) => line
                    .with_animation(("skill-summary", run.generation), gpui::Animation::new(Duration::from_millis(240)), |line, t| line.opacity(t))
                    .into_any_element(),
                None => line.into_any_element(),
            };
            probed("setup-skills-summary", line)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-skill-row-", &bounds))
            .children(rows)
            .children(summary.map(|summary| div().pt_2().child(summary).into_any_element()))
            .when(needs_install, |this| {
                this.child(
                    div().pt_2().flex().child(probed(
                        "setup-install-skills",
                        pill_button("setup-install-skills", label.into(), false, cx.listener(|this, _, _, cx| this.install_skills(None, cx))),
                    )),
                )
            })
            .into_any_element()
    }

    /// Done: what is ready, and only that: the company, the connected agents, then the CEO
    /// (entrepreneur) or the skills brought in (coder).
    fn done_body(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let mode = self.onboarding.path.unwrap_or(SetupPath::Entrepreneur);
        let connected: Vec<&AgentFound> = self
            .onboarding
            .status
            .iter()
            .flat_map(|status| status.found())
            .filter(|agent| self.connected(&agent.id))
            .collect();
        let row = |lead: AnyElement, title: String, detail: AnyElement| {
            div()
                .px_4()
                .py_3()
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_none().w(px(48.0)).flex().justify_center().child(lead))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(detail),
                )
                .into_any_element()
        };
        let muted = |text: String| div().truncate().text_sm().text_color(theme.muted_foreground).child(text).into_any_element();
        let mut rows = Vec::new();
        if let Some(company) = company {
            let tile = div()
                .size(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .bg(theme.foreground)
                .text_color(brand::ink())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(company.initials.clone());
            rows.push(row(tile.into_any_element(), company.name.clone(), muted(format!("Opens in {}", mode.mode_name()))));
        }
        if !connected.is_empty() {
            let marks = div()
                .flex()
                .gap(px(2.0))
                .children(connected.iter().take(3).map(|agent| agent_mark(&agent.id, &agent.name, 14.0)));
            let names: Vec<&str> = connected.iter().map(|agent| agent.name.as_str()).collect();
            rows.push(row(marks.into_any_element(), and_list(&names), muted("Ready on this Mac".into())));
        }
        match mode {
            SetupPath::Entrepreneur => {
                if let Some((_, fox)) = self.ceo() {
                    let line = if self.ceo_brief().is_some() {
                        format!("{CEO_ROLE} · has your brief")
                    } else {
                        format!("{CEO_ROLE} · waiting for your direction")
                    };
                    rows.push(row(
                        crate::shell::molecules::foxes::fox_avatar(&fox.name, fox.portrait.as_ref(), 32.0),
                        fox.name.clone(),
                        div().text_xs().text_color(brand::apricot()).child(line).into_any_element(),
                    ));
                }
            },
            SetupPath::Coder => {
                if let Some(brought) = &self.onboarding.brought {
                    rows.push(row(
                        icon(FOLDER).size(px(18.0)).text_color(brand::apricot()).into_any_element(),
                        "Your skills and memory".into(),
                        muted(brought.clone()),
                    ));
                }
            },
        }
        let title = match self.first_name(cx) {
            Some(first) => headline(&format!("You’re set, {first}."), "In good paws."),
            None => headline("You’re set.", "In good paws."),
        };
        let globe = self.active_globe().map(|globe| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!("Your globe: {}. Make another any time from your light in the top left.", globe.name))
        });
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(title)
            .children(globe)
            .when(!rows.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(brand::panel_raised())
                        .children(rows.into_iter().enumerate().map(|(ix, row)| {
                            div().when(ix > 0, |this| this.border_t_1().border_color(theme.border)).child(row)
                        })),
                )
            })
            .into_any_element()
    }

    fn skip_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        Dialog::new("setup-skip", self.onboarding.skip_confirm)
            .width(px(380.0))
            .title("Skip setup?")
            .description("It won't take long. You can finish it any time from Settings › Setup.")
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.onboarding.skip_confirm = *open;
                cx.notify();
            }))
            .footer(
                div()
                    .flex()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-skip-", &bounds))
                    .child(
                        Button::new("setup-skip-yes", "Skip")
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, window, cx| this.finish_setup("skipped", window, cx))),
                    )
                    .child(Button::new("setup-skip-no", "No, keep going").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.onboarding.skip_confirm = false;
                            window.focus(&this.onboarding.focus, cx);
                            cx.notify();
                        },
                    ))),
            )
            .into_any_element()
    }

    fn rc_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let status = self.onboarding.status.as_ref();
        let rc = status.map(SetupStatus::rc_name).unwrap_or_default();
        let line = status.map(|status| status.line.clone()).unwrap_or_default();
        Dialog::new("setup-rc", self.onboarding.rc_confirm)
            .width(px(480.0))
            .title(format!("Add to {rc}?"))
            .description("Loomfox adds these two lines at the end, once. New Terminal windows will find loomfox.")
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.onboarding.rc_confirm = *open;
                this.onboarding.needs_focus = !*open;
                cx.notify();
            }))
            .child(code_line(&format!("{}\n{line}", setup::RC_MARK), theme))
            .footer(
                div()
                    .flex()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-rc-", &bounds))
                    .child(Button::new("setup-rc-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.onboarding.rc_confirm = false;
                            this.onboarding.needs_focus = true;
                            cx.notify();
                        }),
                    ))
                    .child(
                        Button::new("setup-rc-add", "Add line")
                            .on_click(cx.listener(|this, _, _, cx| this.add_rc_line(cx))),
                    ),
            )
            .into_any_element()
    }

    fn replace_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let target = self.onboarding.replace_confirm;
        let status = self.onboarding.status.as_ref();
        let row = target.and_then(|target| status?.skills.iter().find(|row| row.target == target));
        let (theirs, ours) = row.and_then(|row| row.diff).unwrap_or_default();
        let file = match (target, status) {
            (Some(target), Some(status)) => status.short(&target.file(&status.skills_home)),
            _ => String::new(),
        };
        Dialog::new("setup-replace", target.is_some())
            .width(px(460.0))
            .title("Replace your edited skill?")
            .description(format!("{file} was changed after Loomfox wrote it."))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.onboarding.replace_confirm = None;
                    this.onboarding.needs_focus = true;
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_sm()
                    .child(format!(
                        "{theirs} line{} only in your copy will be lost.",
                        if theirs == 1 { "" } else { "s" }
                    ))
                    .child(div().text_color(theme.muted_foreground).child(format!(
                        "{ours} line{} of Loomfox {} will be added.",
                        if ours == 1 { "" } else { "s" },
                        agent_skill::version()
                    ))),
            )
            .footer(
                div()
                    .flex()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-replace-", &bounds))
                    .child(Button::new("setup-replace-keep", "Keep mine").variant(ButtonVariant::Outline).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.onboarding.replace_confirm = None;
                            this.onboarding.needs_focus = true;
                            this.onboarding.needs_focus = true;
                            cx.notify();
                        }),
                    ))
                    .child(Button::new("setup-replace-yes", "Replace").variant(ButtonVariant::Destructive).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let target = this.onboarding.replace_confirm;
                            this.install_skills(target, cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    /// What is still missing, after setup was finished or skipped.
    fn missing_lines(&self) -> Vec<String> {
        let Some(status) = &self.onboarding.status else { return Vec::new() };
        let mut lines = Vec::new();
        if !status.cli_done() {
            lines.push(match status.link {
                CliLink::Linked => t!("setup.not_on_path", bin = status.short(&status.bin)).into_owned(),
                _ => t!("setup.cli_missing").into_owned(),
            });
        }
        for row in &status.skills {
            match &row.state {
                SkillState::Missing => {
                    lines.push(t!("setup.skills_missing", target = row.target.name).into_owned())
                },
                SkillState::Outdated(_) => {
                    lines.push(t!("setup.skills_outdated", target = row.target.name).into_owned())
                },
                SkillState::New(names) => {
                    lines.push(t!("setup.skills_new", new = crate::i18n::count(names.len(), "setup.new_skills"), target = row.target.name, names = names.join(", ")).into_owned())
                },
                SkillState::Edited => {
                    lines.push(t!("setup.skills_edited", target = row.target.name).into_owned())
                },
                _ => {},
            }
        }
        lines
    }

    /// All that is missing is a newer skill: the nudge says "Update Loomfox skill".
    fn update_only(&self) -> bool {
        self.onboarding.status.as_ref().is_some_and(|status| {
            status.cli_done()
                && status.skill_update()
                && status.skills.iter().all(|row| !matches!(row.state, SkillState::Missing | SkillState::Edited))
        })
    }

    fn nudge_wanted(&self) -> bool {
        setup_enabled()
            && !self.onboarding.open
            && self.projects.state.setup.is_some()
            && !self.missing_lines().is_empty()
    }

    /// The Finish setup card, bottom left, until closed for this run.
    pub(in crate::shell) fn setup_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.nudge_wanted() || self.onboarding.card_closed {
            return None;
        }
        let update_only = self.update_only();
        // A skill new in this build is never written from the card: it opens the skills step,
        // which names each folder, and Install there writes it.
        let new = self.onboarding.status.as_ref().map(SetupStatus::new_skills).unwrap_or_default();
        let new_title = crate::i18n::count(new.len(), "setup.new_skills");
        let (title, button) = match (update_only, new.is_empty()) {
            (true, false) => (new_title, t!("setup.review_install")),
            (true, true) => (t!("setup.update_skill_title").into_owned(), t!("setup.update_skill")),
            _ => (t!("setup.finish").into_owned(), t!("setup.finish")),
        };
        let install_now = update_only && new.is_empty();
        Some(
            div()
                .on_children_prepainted(|bounds, _, _| crate::probe::record_all("setup-card-", &bounds))
                .id("setup-card")
                .absolute()
                .left(px(12.0))
                .bottom(px(44.0))
                .w(px(320.0))
                .p_4()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .rounded(px(12.0))
                .bg(brand::panel_raised())
                .border_1()
                .border_color(theme.border)
                .shadow_md()
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .id("setup-card-close")
                                .size(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|style| style.bg(theme.secondary))
                                .child(icon(X).size(px(14.0)).text_color(theme.muted_foreground))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding.card_closed = true;
                                    cx.notify();
                                })),
                        ),
                )
                .children(if new.is_empty() {
                    self.missing_lines()
                        .into_iter()
                        .map(|line| div().text_sm().text_color(theme.muted_foreground).child(line).into_any_element())
                        .collect::<Vec<_>>()
                } else {
                    // Each new skill once, with what it is and where it goes.
                    let targets: Vec<&str> = self
                        .onboarding
                        .status
                        .iter()
                        .flat_map(|status| status.skills.iter())
                        .filter(|row| matches!(row.state, SkillState::New(_)))
                        .map(|row| row.target.name)
                        .collect();
                    new.iter()
                        .map(|name| {
                            let about = agent_skill::bundled(name).map(|skill| skill.about).unwrap_or_default();
                            let text = t!("setup.new_skill_line", name = name, about = about, targets = targets.join(&t!("setup.and_for"))).into_owned();
                            let bold = gpui::HighlightStyle {
                                font_weight: Some(FontWeight::SEMIBOLD),
                                color: Some(theme.foreground),
                                ..Default::default()
                            };
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(gpui::StyledText::new(text).with_highlights(vec![(0..name.len(), bold)]))
                                .into_any_element()
                        })
                        .collect()
                })
                .child(Button::new("setup-card-finish", button).full_width().on_click(cx.listener(
                    move |this, _, window, cx| {
                        if install_now {
                            this.open_setup(SKILLS, window, cx);
                            this.install_skills(None, cx);
                        } else if update_only {
                            this.open_setup(SKILLS, window, cx);
                        } else {
                            let step = this.first_missing_step();
                            this.open_setup(step, window, cx);
                        }
                    },
                )))
                .into_any_element(),
        )
    }

    /// "Setup incomplete · Finish" (or "Update Loomfox skill") in the footer.
    pub(in crate::shell) fn setup_chip(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.nudge_wanted() {
            return None;
        }
        let update = self.update_only();
        let new = self.onboarding.status.as_ref().map(SetupStatus::new_skills).unwrap_or_default();
        let label = match (update, new.is_empty()) {
            (true, false) => t!("setup.chip_install", new = crate::i18n::count(new.len(), "setup.new_skills")).into_owned(),
            (true, true) => t!("setup.update_skill_title").into_owned(),
            _ => t!("setup.chip_finish").into_owned(),
        };
        Some(
            div()
                .on_children_prepainted(|bounds, _, _| {
                    if let Some(bounds) = bounds.first() {
                        crate::probe::record("setup-chip", *bounds);
                    }
                })
                .id("setup-chip")
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .h(px(22.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .child(icon(CIRCLE_ALERT).size(px(12.0)).text_color(brand::apricot()))
                .child(div().text_color(theme.foreground).child(label))
                .on_click(cx.listener(|this, _, window, cx| {
                    let step = this.first_missing_step();
                    this.open_setup(step, window, cx);
                }))
                .into_any_element(),
        )
    }

    /// Settings › Setup: each step's state, and a way into it.
    pub(in crate::shell) fn setup_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = &self.onboarding.status else { return checking(theme) };
        let open = |id: &'static str, label: &'static str, step: usize, cx: &mut Context<Self>| {
            probed(
                id,
                Button::new(id, label)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_setup(step, window, cx))),
            )
        };
        // Undo for what Connect wrote: only Loomfox's own link, block and untouched skill.
        let remove = |id: &'static str, on_click: ClickAction| {
            probed(
                id,
                Button::new(id, "Remove").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(on_click),
            )
        };
        let pair = |a: Option<AnyElement>, b: Option<AnyElement>| {
            div().flex().items_center().gap_1().children(a).children(b).into_any_element()
        };
        let company =
            self.current_company().map(|company| company.name.clone()).unwrap_or_else(|| "No company yet".into());
        let agents: Vec<String> = status
            .found()
            .map(|agent| match &agent.version {
                Some(version) => format!("{} {version}", agent.name),
                None => agent.name.clone(),
            })
            .collect();
        let cli = match (&status.verified, status.cli_done()) {
            (Some(verified), _) => format!("Loomfox {} at {}", verified.version, status.short(&verified.path)),
            (None, true) => "Linked and on your PATH".into(),
            (None, false) => self.missing_lines().first().cloned().unwrap_or_default(),
        };
        let skills: Vec<String> =
            status.skills.iter().map(|row| format!("{}: {}", row.target.name, row.state.label())).collect();
        let path = self.saved_path();
        let paths = div()
            .flex()
            .gap_1()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("settings-setup-path-", &bounds))
            .children(SetupPath::ALL.into_iter().map(|choice| {
                Button::new(SharedString::from(format!("settings-setup-path-{}", choice.key())), choice.mode_name())
                    .variant(if path == Some(choice) { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_path(choice, cx)))
            }))
            .into_any_element();
        let rows = vec![
            pref_row(
                "Opens in",
                match path {
                    Some(path) => format!("{} when Loomfox starts and after setup", path.mode_name()),
                    None => "Code when Loomfox starts".into(),
                },
                Some(paths),
                theme,
            ),
            check_row(
                "Company",
                !self.companies.is_empty(),
                company,
                Some(open("settings-setup-company", "Change", COMPANY, cx)),
                theme,
            ),
            check_row(
                "Agents",
                !agents.is_empty(),
                if agents.is_empty() { "None found on your PATH".into() } else { agents.join(", ") },
                Some(open("settings-setup-agents", "Review", AGENTS, cx)),
                theme,
            ),
            check_row(
                "Command line",
                status.cli_done(),
                cli,
                Some(pair(
                    (!status.cli_done()).then(|| open("settings-setup-cli", "Set up", CLI, cx)),
                    (status.link == CliLink::Linked || status.rc_has_block).then(|| {
                        remove("settings-setup-cli-remove", Box::new(cx.listener(|this, _, _, cx| this.remove_cli(cx))))
                    }),
                )),
                theme,
            ),
            check_row(
                "Skills",
                status.skills_done(),
                match status.new_skills() {
                    new if new.is_empty() => skills.join(" · "),
                    new => format!(
                        "{} new skill{} to install: {}",
                        new.len(),
                        if new.len() == 1 { "" } else { "s" },
                        new.join(", ")
                    ),
                },
                Some(pair(
                    (!status.skills_done()).then(|| {
                        open("settings-setup-skills", if status.skill_update() && !status.skill_new() { "Update" } else { "Install" }, SKILLS, cx)
                    }),
                    status
                        .skills
                        .iter()
                        .any(|row| matches!(row.state, SkillState::Current | SkillState::Outdated(_) | SkillState::New(_)))
                        .then(|| remove("settings-setup-skills-remove", Box::new(cx.listener(|this, _, _, cx| this.remove_skills(cx))))),
                )),
                theme,
            ),
        ];
        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("settings-setup-row-", &bounds))
            .children(rows)
            .children(self.onboarding.message.clone().filter(|_| !self.onboarding.open).map(|(ok, text)| {
                div().text_sm().text_color(if ok { theme.muted_foreground } else { theme.destructive }).child(text)
            }))
            .child(
                div().pt_1().child(probed(
                    "settings-setup-again",
                    Button::new("settings-setup-again", "Run setup again")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, window, cx| this.open_setup(NAME, window, cx))),
                )),
            )
            .into_any_element()
    }
}

/// `element`, recorded as `name` for the click checks.
pub(in crate::shell) fn probed(name: impl Into<String>, element: impl IntoElement) -> AnyElement {
    let name = name.into();
    // GPUI tests find it by the same name (`debug_bounds`).
    let selector = name.clone();
    div()
        .debug_selector(move || selector)
        .flex()
        .on_children_prepainted(move |bounds, _, _| {
            if let Some(bounds) = bounds.first() {
                crate::probe::record(name.clone(), *bounds);
            }
        })
        .child(element)
        .into_any_element()
}

/// [`probed`] for an element that gives way in a row: the wrapper may shrink below its
/// content's width, so the element's own `min_w_0` and truncation take effect.
pub(in crate::shell) fn probed_shrink(name: impl Into<String>, element: impl IntoElement) -> AnyElement {
    let name = name.into();
    let selector = name.clone();
    div()
        .debug_selector(move || selector)
        .flex()
        .min_w_0()
        .on_children_prepainted(move |bounds, _, _| {
            if let Some(bounds) = bounds.first() {
                crate::probe::record(name.clone(), *bounds);
            }
        })
        .child(element)
        .into_any_element()
}

/// Each step's illustration and its size, none used twice. The name step and the path step
/// have none (the path cards carry their own), nor the skill shown on its own.
fn step_art(kind: usize) -> Option<(Art, f32, f32)> {
    match kind {
        NAME | PATH | SKILLS | PHONE => None,
        COMPANY => Some((Art::Welcome, ART_W, ART_H)),
        AGENTS => Some((Art::Agents, ART_W, ART_H)),
        CEO => Some((Art::Hire, ART_W, ART_H)),
        BRING => Some((Art::Skills, ART_W, ART_H)),
        CLI => Some((Art::Empty, 280.0, 280.0)),
        _ => Some((Art::Done, ART_W, ART_H)),
    }
}

/// A step's headline: its words, then the phrase in orange italics (the view's one highlight).
pub(in crate::shell) fn headline(lead: &str, accent: &str) -> Div {
    div()
        .font_family(crate::tokens::fonts::headline())
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap_x(px(10.0))
        .text_size(px(40.0))
        .line_height(px(44.0))
        .font_weight(FontWeight::NORMAL)
        .child(lead.to_string())
        .child(div().italic().text_color(brand::fox_orange()).child(accent.to_string()))
}

/// The plainer headline of the working steps (agents, skills).
fn title_line(title: &str) -> Div {
    div().text_size(px(28.0)).line_height(px(32.0)).font_weight(FontWeight::SEMIBOLD).child(title.to_string())
}

/// A small muted label in sentence case: "Your name", "Step 2 of 6 · Your company".
pub(in crate::shell) fn small_label(text: &str, theme: &Theme) -> Div {
    div().text_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(text.to_string())
}

/// The flow's main button: a chalk pill, with ⌘↵ after it when `keys`.
pub(in crate::shell) fn pill_button(
    id: &'static str,
    label: String,
    keys: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_5()
        .py(px(9.0))
        .rounded_full()
        .bg(hsla(30.0 / 360.0, 0.08, 0.96, 1.0))
        .text_color(hsla(0.0, 0.0, 0.04, 1.0))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|style| style.bg(hsla(30.0 / 360.0, 0.08, 0.88, 1.0)))
        .active(|style| style.opacity(0.85))
        .on_click(on_click)
        .child(label)
        .when(keys, |this| this.child(div().text_xs().opacity(0.6).child("⌘↵")))
}

/// The chalk pill as a row action: the size of an extra-small button, for lists where
/// [`pill_button`] would be too large.
pub(in crate::shell) fn chalk_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .h(px(26.0))
        .px_3()
        .rounded_full()
        .bg(hsla(30.0 / 360.0, 0.08, 0.96, 1.0))
        .text_color(hsla(0.0, 0.0, 0.04, 1.0))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|style| style.bg(hsla(30.0 / 360.0, 0.08, 0.88, 1.0)))
        .active(|style| style.opacity(0.85))
        .on_click(on_click)
        .child(label.into())
}

/// "Claude Code", "Claude Code and Codex", "Claude Code, Codex and Gemini CLI".
fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The Mac account's full name (`LOOMFOX_FULL_NAME` in checks), read once: the first step's
/// name, and from it the first company's. Never the login short name, which is often a handle.
fn mac_full_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(full_user_name).clone()
}

/// Reads the full name off the UI thread, once, so the first step never waits on it.
pub(in crate::shell) fn prime_default_company_name() {
    std::thread::spawn(mac_full_name);
}

fn full_user_name() -> String {
    if let Some(name) = std::env::var_os("LOOMFOX_FULL_NAME") {
        return name.to_string_lossy().into_owned();
    }
    if cfg!(test) || cfg!(feature = "screenshot") {
        return String::new();
    }
    // What NSFullUserName() returns: the account's full name.
    loomfox_core::platform::command("/usr/bin/id")
        .arg("-F")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default()
}

/// "Mary Ann Lee" → "Mary's company"; no name → "My company".
/// "{first name}'s globe", else "My globe".
fn globe_name_for(full_name: &str) -> String {
    match full_name.split_whitespace().next() {
        Some(first) => format!("{first}'s globe"),
        None => "My globe".into(),
    }
}

/// Makes `account` the active globe, kept in the UI state.
fn data_activate(shell: &mut Shell, account: &str) {
    shell.reload_globes();
    let hue = shell.globes.iter().find(|globe| globe.account == account).map(|globe| globe.hue).unwrap_or(0);
    crate::data::set_active_globe(Some(account.to_string()), hue);
    shell.projects.state.view.globe = Some(account.to_string());
    shell.projects.state.save();
}

fn company_name_for(full_name: &str) -> String {
    match full_name.split_whitespace().next() {
        Some(first) => format!("{first}'s company"),
        None => "My company".into(),
    }
}

/// The name typed in Rename, or the default when it was left empty.
fn chosen_company_name(typed: &str, default: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() { default.to_string() } else { typed.to_string() }
}

/// "Alex's company" → "AC".
fn initials(name: &str) -> String {
    name.split_whitespace().take(2).filter_map(|word| word.chars().next()).flat_map(char::to_uppercase).collect()
}

/// "1 project", "2 projects".
fn plural(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// "2 projects · 1 bot", leaving out what there is none of; None for an empty company.
#[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
pub(in crate::shell) fn company_counts(projects: usize, workers: usize) -> Option<String> {
    let parts: Vec<String> = [(projects, "project"), (workers, "bot")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, one)| plural(count, one))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Whether a label shows a zero count ("0 workers", "Doing 0") or says there is nothing.
#[cfg_attr(not(any(test, feature = "screenshot")), allow(dead_code))]
pub(in crate::shell) fn shows_zero(label: &str) -> bool {
    let lower = label.to_lowercase();
    lower.split(|ch: char| ch.is_whitespace() || ch == '·' || ch == '/').any(|word| word == "0" || word == "$0.00")
        || lower.contains("no tasks")
        || lower.contains("nothing")
}

fn checking(theme: &Theme) -> AnyElement {
    div().text_sm().text_color(theme.muted_foreground).child("Checking…").into_any_element()
}

/// ✓ or ! · label · text · an optional action at the end.
/// A preference among the checklist's rows: lined up with them, with no mark (nothing to do).
fn pref_row(label: &str, text: String, action: Option<AnyElement>, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap_3()
        .child(div().flex_none().w(px(16.0)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().font_weight(FontWeight::MEDIUM).child(label.to_string()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(text)),
        )
        .children(action)
        .into_any_element()
}

fn check_row(label: &str, done: bool, text: String, action: Option<AnyElement>, theme: &Theme) -> AnyElement {
    // Not done yet is quiet: an empty circle, never an alert.
    let (glyph, color): (&[u8], Hsla) =
        if done { (CHECK, brand::success()) } else { (CIRCLE_DASHED, theme.muted_foreground) };
    div()
        .flex()
        .items_start()
        .gap_3()
        .child(div().pt(px(2.0)).child(icon(glyph).size(px(16.0)).text_color(color)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().font_weight(FontWeight::MEDIUM).child(label.to_string()))
                .child(div().text_sm().text_color(theme.muted_foreground).child(text)),
        )
        .children(action)
        .into_any_element()
}

/// The emerald check a skill row lands on: it scales and fades in, or only fades without motion.
fn appear_check(id: String, reduced: bool) -> AnyElement {
    let check = icon(CIRCLE_CHECK).size(px(14.0)).text_color(brand::ready());
    gpui::AnimationExt::with_animation(
        check,
        SharedString::from(id),
        gpui::Animation::new(Duration::from_millis(if reduced { 160 } else { 220 })).with_easing(motion::ease_out),
        move |check, t| {
            let check = check.opacity(t);
            if reduced { check } else { check.with_transformation(gpui::Transformation::scale(gpui::size(0.4 + 0.6 * t, 0.4 + 0.6 * t))) }
        },
    )
    .into_any_element()
}

fn code_line(text: &str, theme: &Theme) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded(px(6.0))
        .bg(brand::panel_raised())
        .border_1()
        .border_color(theme.border)
        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
        .text_xs()
        .flex()
        .flex_col()
        .children(text.lines().map(|line| div().child(line.to_string())))
}

/// A failed skill write in plain words, with the home folder as `~`: which folder is a file,
/// where Loomfox can't write, a full disk. Anything else as the system said it.
fn plain_error(error: &str, home: &Path) -> String {
    let short = |path: &Path| {
        let text = path.display().to_string();
        match text.strip_prefix(&home.display().to_string()) {
            Some(rest) => format!("~{rest}"),
            None => text,
        }
    };
    // "Could not make /path: Not a directory (os error 20)": the path is up to the last ": ".
    let path = error.find('/').and_then(|start| {
        let rest = &error[start..];
        rest.rfind(": ").map(|end| PathBuf::from(&rest[..end]))
    });
    let has = |code: &str, words: &str| error.contains(&format!("(os error {code})")) || error.contains(words);
    if has("20", "Not a directory")
        && let Some(path) = &path
        && let Some(file) = path.ancestors().skip(1).find(|at| std::fs::symlink_metadata(at).is_ok_and(|meta| meta.is_file()))
    {
        return format!("{} is a file, not a folder", short(file));
    }
    if has("13", "Permission denied") || has("1", "Operation not permitted") {
        let folder = path.as_deref().and_then(|path| path.ancestors().find(|at| at.is_dir())).map(short);
        return match folder {
            Some(folder) => format!("Loomfox can't write to {folder}"),
            None => "Loomfox isn't allowed to write there".to_string(),
        };
    }
    if has("28", "No space left") {
        return "The disk is full".to_string();
    }
    if has("30", "Read-only file system") {
        return "That disk is read-only".to_string();
    }
    error.replace(&home.display().to_string(), "~")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(rows: Vec<(&'static str, Result<SkillOutcome, String>)>) -> SkillRun {
        SkillRun { started: Default::default(), at: 0, rows, generation: 0 }
    }

    #[test]
    fn both_paths_ask_about_the_phone_just_before_done() {
        for order in [ENTREPRENEUR_ORDER, CODER_ORDER] {
            assert_eq!(order[order.len() - 2..], [PHONE, DONE]);
        }
        assert_eq!(STEPS[PHONE], "Your phone");
        assert_eq!(STEPS[DONE], "Done");
        assert_eq!(STEPS.len(), DONE + 1);
    }

    #[test]
    fn the_phone_choice_outlives_finishing_setup() {
        let old = SetupRecord { outcome: String::new(), skipped: vec!["Agents".into()], path: Some("coder".into()), phone: Some("not_now".into()) };
        // Finished without picking again: the earlier choices stay.
        let kept = finished_record(old.clone(), "completed", None, None);
        assert_eq!((kept.outcome.as_str(), kept.path.as_deref(), kept.phone.as_deref(), kept.skipped.len()), ("completed", Some("coder"), Some("not_now"), 1));
        let picked = finished_record(old, "skipped", Some(SetupPath::Entrepreneur), Some(PhoneChoice::ThisComputer));
        assert_eq!((picked.path.as_deref(), picked.phone.as_deref()), (Some("entrepreneur"), Some("this_computer")));
    }

    #[test]
    fn a_skill_run_resolves_its_rows_one_by_one() {
        let run = run(vec![
            ("claude", Ok(SkillOutcome::Installed)),
            ("codex", Err("No room.".into())),
            ("cursor", Ok(SkillOutcome::Updated("0.0.9".into()))),
        ]);
        let at = |ms: u64, id: &str| run.phase(id, Duration::from_millis(ms), false);
        assert_eq!(at(0, "claude"), Some(RowPhase::Installing));
        assert_eq!(at(0, "codex"), Some(RowPhase::Pending));
        assert_eq!(at(150, "claude"), Some(RowPhase::Done(Ok(SkillOutcome::Installed))));
        assert_eq!(at(150, "codex"), Some(RowPhase::Installing));
        assert_eq!(at(150, "cursor"), Some(RowPhase::Pending));
        // A failed write never lands on a check.
        assert_eq!(at(250, "codex"), Some(RowPhase::Done(Err("No room.".into()))));
        assert_eq!(at(300, "cursor"), Some(RowPhase::Done(Ok(SkillOutcome::Updated("0.0.9".into())))));
        assert_eq!(at(0, "kiro"), None);
        assert_eq!(run.length(), Duration::from_millis(300));
        // Without motion every row has its result at once.
        assert_eq!(run.phase("cursor", Duration::ZERO, true), Some(RowPhase::Done(Ok(SkillOutcome::Updated("0.0.9".into())))));
    }

    #[test]
    fn skill_versions_show_without_the_build() {
        assert_eq!(short_version("0.1.0+c1115ef6"), "v0.1.0");
        assert_eq!(short_version("0.1.0"), "v0.1.0");
    }

    #[test]
    fn an_update_between_builds_of_one_version_says_so() {
        assert_eq!(updated_text("0.1.3+0d3f3d78", "0.1.3+f5e32ceb"), "Updated to this build");
        assert_eq!(updated_text("0.1.2+0d3f3d78", "0.1.3+f5e32ceb"), "Updated v0.1.2 → v0.1.3");
        assert_eq!(updated_text("unversioned", "0.1.3+f5e32ceb"), "Updated");
        assert_eq!(ready_text("0.1.3+0d3f3d78", "0.1.3+f5e32ceb"), "Update ready · newer v0.1.3 build");
        assert_eq!(ready_text("older", "0.1.3+f5e32ceb"), "Update ready");
    }

    #[test]
    fn the_first_company_is_named_for_the_user() {
        assert_eq!(company_name_for("Mina Park"), "Mina's company");
        assert_eq!(company_name_for("Mary Ann Lee"), "Mary's company");
        assert_eq!(company_name_for("  Alex  "), "Alex's company");
        assert_eq!(company_name_for(""), "My company");
        assert_eq!(company_name_for("   "), "My company");
        assert_eq!(initials("Alex's company"), "AC");
    }

    #[test]
    fn rename_keeps_the_default_until_a_name_is_typed() {
        assert_eq!(chosen_company_name("", "Alex's company"), "Alex's company");
        assert_eq!(chosen_company_name("   ", "Alex's company"), "Alex's company");
        assert_eq!(chosen_company_name(" Den Labs ", "Alex's company"), "Den Labs");
    }

    #[test]
    fn labels_never_show_zero_counts() {
        assert_eq!(company_counts(0, 0), None);
        assert_eq!(company_counts(2, 1).as_deref(), Some("2 projects · 1 bot"));
        assert!(shows_zero("0 code projects · 0 workers"));
        assert!(shows_zero("Doing 0 · Review 0"));
        assert!(shows_zero("Needs a look: nothing"));
        assert!(!shows_zero("10 workers · 1 working"));
        assert!(!shows_zero("Doing 2"));
    }

    #[test]
    fn the_company_default_follows_the_name() {
        assert_eq!(chosen_company_name("", &company_name_for("Alex Kim")), "Alex's company");
        assert_eq!(chosen_company_name("", &company_name_for("")), "My company");
        assert_eq!(chosen_company_name("Den Labs", &company_name_for("Alex Kim")), "Den Labs");
    }

    #[cfg(unix)]
    /// A fixture home: two library skills (one also linked from Claude Code's folder), one
    /// Claude-only skill, Loomfox's own skill, and CLAUDE.md.
    fn fixture_home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let skill = |dir: &Path, name: &str| {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(name).join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
        };
        let library = home.path().join(".agents/skills");
        skill(&library, "review");
        skill(&library, "deploy");
        let claude = Target::by_agent("claude").unwrap().root(home.path());
        std::fs::create_dir_all(&claude).unwrap();
        std::os::unix::fs::symlink(library.join("review"), claude.join("review")).unwrap();
        skill(&claude, "notes");
        skill(&claude, agent_skill::NAME);
        std::fs::write(claude.parent().unwrap().join("CLAUDE.md"), "Be brief.\n").unwrap();
        home
    }

    #[cfg(unix)]
    #[test]
    fn the_scan_lists_each_skill_once_and_only_places_with_something() {
        let home = fixture_home();
        let found = scan_bring(home.path());
        let titles: Vec<&str> = found.iter().map(|source| source.title).collect();
        assert_eq!(titles, ["Shared skills (skills.sh)", "Claude Code skills", "Memory and instructions"]);
        assert_eq!(found[0].count(), "2 skills");
        // The link into the library counts there; Loomfox's own skill not at all.
        assert_eq!(found[1].count(), "1 skill");
        assert_eq!(found[2].count(), "1 file");
        assert!(scan_bring(tempfile::tempdir().unwrap().path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn bringing_in_links_into_loomfox_and_leaves_the_originals() {
        let home = fixture_home();
        let found = scan_bring(home.path());
        let chosen: Vec<&BringSource> = found.iter().collect();
        let (brought, errors) = bring_in(home.path(), &chosen, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(brought, 4);
        let level = home.path().join(".loomfox");
        let review = std::fs::read_link(level.join("skills/review")).unwrap();
        assert_eq!(review, home.path().join(".agents/skills/review").real_path().unwrap());
        assert!(std::fs::symlink_metadata(level.join("memories/CLAUDE.md")).unwrap().file_type().is_symlink());
        assert!(home.path().join(".agents/skills/review/SKILL.md").is_file());
        // Again: nothing new, nothing refused.
        let (again, errors) = bring_in(home.path(), &chosen, false);
        assert_eq!((again, errors.len()), (1, 0));
    }

    #[cfg(unix)]
    #[test]
    fn copies_are_loomfoxs_own() {
        let home = fixture_home();
        let found = scan_bring(home.path());
        let (brought, errors) = bring_in(home.path(), &[&found[1]], true);
        assert_eq!((brought, errors.len()), (1, 0));
        let notes = home.path().join(".loomfox/skills/notes");
        assert!(!std::fs::symlink_metadata(&notes).unwrap().file_type().is_symlink());
        assert!(notes.join("SKILL.md").is_file());
    }

    #[test]
    fn and_lists_read_as_english() {
        assert_eq!(and_list(&[]), "");
        assert_eq!(and_list(&["Codex"]), "Codex");
        assert_eq!(and_list(&["Claude Code", "Codex"]), "Claude Code and Codex");
        assert_eq!(and_list(&["Claude Code", "Codex", "Gemini CLI"]), "Claude Code, Codex and Gemini CLI");
    }

    #[test]
    fn the_brief_lives_in_the_ceos_memory() {
        assert_eq!(
            brief_path(Path::new("/c"), "reed"),
            Path::new("/c/foxes/reed/memories/brief.md")
        );
    }

    #[test]
    fn setup_never_runs_or_writes_in_tests() {
        assert!(!setup_enabled());
        assert!(writes_allowed().is_err());
    }

    #[test]
    fn failed_writes_read_in_plain_words() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        std::fs::create_dir_all(home.join(".agents")).unwrap();
        std::fs::write(home.join(".agents/skills"), "").unwrap();
        let raw = format!("Could not make {}/.agents/skills/loomfox-cli: Not a directory (os error 20)", home.display());
        assert_eq!(super::plain_error(&raw, home), "~/.agents/skills is a file, not a folder");
        let raw = format!("Could not write {}/.agents/x/SKILL.md: Permission denied (os error 13)", home.display());
        assert_eq!(super::plain_error(&raw, home), "Loomfox can't write to ~/.agents");
        assert_eq!(super::plain_error("Could not write /v/SKILL.md: No space left on device (os error 28)", home), "The disk is full");
        assert_eq!(super::plain_error("Something else", home), "Something else");
    }
}
