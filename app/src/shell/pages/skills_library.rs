//! Companies › Skills: the company's skill library. The table lists the company's and the globe's
//! skills with where each came from, its version and any update, the workers that have it and its
//! level; a skill's page shows its files, its SKILL.md, its source and a switch per worker; Add
//! skill installs one from skills.sh, clones a git URL or copies a folder. The data is
//! `loomfox_core::skill_library`.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Div, Entity, Focusable, FontWeight, PathPromptOptions, Subscription,
    Window, div, prelude::*, px,
};
use loomfox_core::Level;
use loomfox_core::skill_library::{self, Found, LibrarySkill, SkillFile, Source, Update};
use loomfox_core::skills;

use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{Page, page_scroll, probed_wide};
use crate::tokens::brand;
use crate::tokens::fonts;
use crate::tokens::icons::{
    ARROW_UP, BOOK_OPEN, BOX, BUILDING_2, CHECK, CHEVRON_RIGHT, FILE, FILE_TEXT, FOLDER, GITHUB, GLOBE, PLUS,
    REFRESH_CCW, SEARCH, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dialog::{Dialog, Modal, ModalPlacement};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::tooltip::Tooltip;

/// The table's source filter.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::shell) enum SourceFilter {
    #[default]
    All,
    SkillsSh,
    Git,
    Local,
}

impl SourceFilter {
    const ALL: [SourceFilter; 4] = [
        SourceFilter::All,
        SourceFilter::SkillsSh,
        SourceFilter::Git,
        SourceFilter::Local,
    ];

    fn label(self) -> &'static str {
        match self {
            SourceFilter::All => "All",
            SourceFilter::SkillsSh => "skills.sh",
            SourceFilter::Git => "GitHub",
            SourceFilter::Local => "Local",
        }
    }

    fn admits(self, source: &Source) -> bool {
        match self {
            SourceFilter::All => true,
            SourceFilter::SkillsSh => matches!(source, Source::SkillsSh { .. }),
            SourceFilter::Git => matches!(source, Source::Git { .. }),
            // A skill in an agent's folder is local too: nothing says where it came from.
            SourceFilter::Local => matches!(source, Source::Local | Source::Agent { .. }),
        }
    }
}

/// The table's level filter: the company's skills, the globe's, or the skills.sh library's that
/// no level has yet.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::shell) enum LevelFilter {
    #[default]
    All,
    Company,
    Globe,
    Library,
}

impl LevelFilter {
    const ALL: [LevelFilter; 4] = [
        LevelFilter::All,
        LevelFilter::Company,
        LevelFilter::Globe,
        LevelFilter::Library,
    ];

    fn label(self) -> &'static str {
        match self {
            LevelFilter::All => "All levels",
            LevelFilter::Company => "Company",
            LevelFilter::Globe => "Globe",
            LevelFilter::Library => "Library",
        }
    }

    fn admits(self, level: Option<Level>) -> bool {
        match self {
            LevelFilter::All => true,
            LevelFilter::Company => level == Some(Level::Company),
            LevelFilter::Globe => level == Some(Level::Globe),
            LevelFilter::Library => level.is_none(),
        }
    }
}

/// The Skills pages' state.
pub(in crate::shell) struct SkillsUi {
    pub search: Entity<TextInput>,
    pub source: SourceFilter,
    pub level: LevelFilter,
    /// Check for updates' answers, by skill folder.
    pub checks: HashMap<PathBuf, Result<Option<Update>, String>>,
    pub checking: bool,
    pub updating: HashSet<PathBuf>,
    pub error: Option<String>,
    /// The skill page's open file (relative to the skill), shown as source instead of rendered.
    pub file: Option<String>,
    pub source_view: bool,
    /// The skill Remove asks about.
    pub remove: Option<String>,
    pub add: Option<AddForm>,
    /// The skill folders Review changes / See the diff shows the updates of.
    pub diff: Option<Vec<PathBuf>>,
    /// "/" focuses the search.
    _slash: Subscription,
    /// What the skill page last read from disk, so a frame doesn't read it again.
    files: RefCell<Option<(PathBuf, Vec<SkillFile>)>>,
    text: RefCell<Option<(PathBuf, Option<String>)>>,
}

impl SkillsUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            search: cx.new(|cx| {
                TextInput::new(cx)
                    .placeholder("Search skills")
                    .bare()
            }),
            source: SourceFilter::All,
            level: LevelFilter::All,
            checks: HashMap::new(),
            checking: false,
            updating: HashSet::new(),
            error: None,
            file: None,
            source_view: false,
            remove: None,
            add: None,
            diff: None,
            _slash: cx.observe_keystrokes(|this: &mut Shell, event, window, cx| {
                let key = &event.keystroke;
                if key.key == "/"
                    && !key.modifiers.modified()
                    && this.mode == crate::shell::COMPANIES_MODE
                    && this.co.page == Page::Skills
                    && this.skl.add.is_none()
                    && this.root_focus.is_focused(window)
                {
                    let search = this.skl.search.focus_handle(cx);
                    window.focus(&search, cx);
                }
            }),
            files: RefCell::new(None),
            text: RefCell::new(None),
        }
    }

    fn forget_reads(&self) {
        self.files.replace(None);
        self.text.replace(None);
    }
}

/// The Add skill dialog: a skills.sh search, a git URL or a folder, and who gets it.
pub(in crate::shell) struct AddForm {
    pub tab: usize,
    pub query: Entity<TextInput>,
    pub url: Entity<TextInput>,
    pub folder: Option<PathBuf>,
    pub results: Option<Vec<Found>>,
    pub searching: bool,
    /// Counts the query's changes, so only the last one's pause searches.
    pub typed: usize,
    pub pick: Option<usize>,
    /// The workers that get it, by id.
    pub give: BTreeSet<String>,
    pub busy: bool,
    pub error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

const SKILLS_SH: usize = 0;
const GIT_URL: usize = 1;
const LOCAL_FOLDER: usize = 2;
/// How long typing in the skills.sh search waits before it searches.
const SEARCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(450);

fn source_icon(source: &Source) -> &'static [u8] {
    match source {
        Source::SkillsSh { .. } => BOX,
        Source::Git { .. } => GITHUB,
        Source::Agent { .. } | Source::Local => FOLDER,
    }
}

/// A skill's level: None for one only in the skills.sh library.
fn level_icon(level: Option<Level>) -> &'static [u8] {
    match level {
        Some(Level::Globe) => GLOBE,
        Some(_) => BUILDING_2,
        None => BOOK_OPEN,
    }
}

fn level_label(level: Option<Level>) -> &'static str {
    match level {
        Some(Level::Fox) => "Bot",
        Some(Level::Company) => "Company",
        Some(Level::Globe) => "Globe",
        None => "Library",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `path` with the home folder as `~`.
fn short_path(path: &Path) -> String {
    let text = path.display().to_string();
    match loomfox_core::platform::home().map(PathBuf::from) {
        Some(home) if !home.as_os_str().is_empty() && path.starts_with(&home) => {
            format!("~{}", &text[home.display().to_string().len()..])
        }
        _ => text,
    }
}

/// The workers that get `skill` from its level (not those with their own of that name, nor those
/// that turned it off).
fn users<'a>(company: &'a CompanyView, skill: &LibrarySkill) -> Vec<&'a FoxView> {
    company
        .profiles
        .iter()
        .filter(|fox| {
            fox.skills
                .iter()
                .any(|(name, level)| name == &skill.name && Some(*level) == skill.level)
        })
        .collect()
}

fn own_copy(fox: &FoxView, name: &str) -> bool {
    fox.skills
        .iter()
        .any(|(skill, level)| skill == name && *level == Level::Fox)
}

/// The skills the table lists: Loomfox's own are every worker's and are left out.
fn listed(company: &CompanyView) -> impl Iterator<Item = &LibrarySkill> {
    company
        .library
        .iter()
        .filter(|skill| !loomfox_core::agent_skill::is_bundled(&skill.name))
}

/// What an update brings, in a few words, for the table and the skill page.
fn update_short(update: &Update) -> String {
    match (update.behind, update.version.as_deref()) {
        (Some(commits), _) => format!("{} behind", plural(commits, "commit", "commits")),
        (None, Some(version)) => format!("{version} available"),
        (None, None) => "update available".into(),
    }
}

fn update_sentence(name: &str, update: &Update) -> String {
    match (update.behind, update.version.as_deref()) {
        (Some(commits), version) => format!(
            "{name} is {} behind its repository{}.",
            plural(commits, "commit", "commits"),
            version.map(|version| format!(" ({version})")).unwrap_or_default()
        ),
        (None, Some(version)) => format!("{name} {version} is available."),
        (None, None) => format!("{name} has changed in its repository."),
    }
}

/// What the Version column shows: the version, else the commit, else when it was last edited.
fn version_text(skill: &LibrarySkill) -> String {
    if let Some(version) = &skill.version {
        return version.clone();
    }
    if let Some(commit) = &skill.commit {
        return commit.chars().take(7).collect();
    }
    if let Source::SkillsSh { commit, .. } = &skill.source
        && !commit.is_empty()
    {
        return commit.chars().take(7).collect();
    }
    match skill.edited {
        Some(at) => format!(
            "edited {}",
            loomfox_core::time::ago(at, loomfox_core::time::now_secs())
        ),
        None => "—".into(),
    }
}

/// The second line of the Source column: the source's key, or the folder within the level.
fn source_detail(skill: &LibrarySkill) -> String {
    if let Some(key) = skill.key() {
        return if skill.copy_of.is_some() { format!("{key} · copy") } else { key };
    }
    if let Source::Agent { .. } = skill.source {
        return "its skills folder".into();
    }
    if matches!(skill.source, Source::Git { .. }) {
        return "no remote".into();
    }
    let file = skill
        .entry
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    match skill.level {
        Some(Level::Globe) => format!("globe/skills/{file}"),
        Some(_) => format!("skills/{file}"),
        None => "on this computer".into(),
    }
}

/// Whether Loomfox checks and updates a skill itself (see [`skill_library::updates_here`]).
fn updatable(skill: &LibrarySkill) -> bool {
    skill_library::updates_here(skill)
}

/// What the Source card says when Loomfox doesn't check a skill.
fn no_check_note(skill: &LibrarySkill) -> &'static str {
    if matches!(skill.source, Source::Git { .. }) {
        "It comes from a git checkout. Update it with git pull in its folder, or the checkout's own tool."
    } else {
        "A local skill has nowhere to update from."
    }
}

/// The Skills page's line under its title.
fn subtitle(company: &str, of_company: usize, of_globe: usize, of_library: usize) -> String {
    let mut line =
        format!("What your bots know how to do. {of_company} from {company}, {of_globe} from your globe.");
    if of_library > 0 {
        line.push_str(&format!(
            " {} on this computer that no bot has yet.",
            if of_library == 1 { "1 more is".to_string() } else { format!("{of_library} more are") }
        ));
    }
    line
}

/// How many of `skills` at `level` each source chip counts, in [`SourceFilter::ALL`]'s order.
fn source_counts(skills: &[&LibrarySkill], level: LevelFilter) -> [usize; 4] {
    SourceFilter::ALL.map(|filter| {
        skills
            .iter()
            .filter(|skill| level.admits(skill.level) && filter.admits(&skill.source))
            .count()
    })
}

/// What an empty table offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmptyAction {
    AddSkill,
    ShowLibrary,
    ShowAllSources,
    ClearSearch,
}

impl EmptyAction {
    fn label(self) -> &'static str {
        match self {
            EmptyAction::AddSkill => "Add skill",
            EmptyAction::ShowLibrary => "Show the library",
            EmptyAction::ShowAllSources => "Show every source",
            EmptyAction::ClearSearch => "Clear the search",
        }
    }
}

/// What the table says when nothing is shown, and what it offers: `total` skills in all,
/// `at_level` at the level picked, `in_library` only in the library.
fn empty_state(
    company: &str,
    total: usize,
    at_level: usize,
    level: LevelFilter,
    source: SourceFilter,
    query: &str,
    in_library: usize,
) -> (String, Vec<EmptyAction>) {
    use EmptyAction::*;
    if total == 0 {
        return (
            "No skills yet. Add one from skills.sh, a git repository or a folder.".into(),
            vec![AddSkill],
        );
    }
    if at_level == 0 {
        let library = || if in_library > 0 { vec![ShowLibrary, AddSkill] } else { vec![AddSkill] };
        return match level {
            LevelFilter::Globe => (
                "Your globe has no skills yet. A globe skill reaches the bots of every company: open one from the library and give it to the globe.".into(),
                library(),
            ),
            LevelFilter::Company => (
                format!("{company} has no skills of its own yet."),
                library(),
            ),
            _ => (
                "No other skills on this computer. Skills you add from skills.sh are installed for every agent, and show up here.".into(),
                vec![AddSkill],
            ),
        };
    }
    if !query.is_empty() {
        return (format!("No skill matches “{query}”."), vec![ClearSearch]);
    }
    let where_ = match level {
        LevelFilter::All => String::new(),
        LevelFilter::Library => " in the library".into(),
        LevelFilter::Company => format!(" in {company}"),
        LevelFilter::Globe => " on your globe".into(),
    };
    let kind = match source {
        SourceFilter::SkillsSh => "skills.sh",
        SourceFilter::Git => "GitHub",
        SourceFilter::Local => "local",
        SourceFilter::All => "",
    };
    (format!("No {kind} skills{where_}."), vec![ShowAllSources, AddSkill])
}

/// The name a git URL or a folder gives the skill it adds.
fn name_from(text: &str) -> String {
    text.trim()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .to_string()
}


// The design's colors this page uses that the theme has no slot for.
const FG: u32 = 0xF6F5F4;
const MUTED: u32 = 0xAAA9AD;
const DIM: u32 = 0x8D8C90;
const DOT: u32 = 0x3A3A3D;
const LINE: u32 = 0x303032;
const DIVIDER: u32 = 0x232326;
const CARD: u32 = 0x161618;
const FIELD: u32 = 0x0B0B0C;
const SEG_TRACK: u32 = 0x141416;
const SEG_ON: u32 = 0x2A2A2D;
const ROW_HOVER: u32 = 0x1A1A1C;
const FILES_BG: u32 = 0x121214;
const FRONT_BG: u32 = 0x0F0F10;
const NOTICE_LINE: u32 = 0x3A3226;
const NOTICE_BG: u32 = 0x17140F;
const DANGER: u32 = 0xF26D6D;
const DANGER_LINE: u32 = 0x4A2A2A;
const PICKED_LINE: u32 = 0x8A8170;
const PICKED_BG: u32 = 0x1D1B17;
const RADIO_OFF: u32 = 0x6F6E72;
const TOGGLE_OFF: u32 = 0x3A3A3D;
/// The faces a Used by stack shows before "+N".
const STACK: usize = 4;

fn hex(value: u32) -> gpui::Hsla {
    gpui::rgb(value).into()
}

/// The design's card: a 12px-round panel with a hairline border.
fn card() -> Div {
    div()
        .rounded(px(12.0))
        .border_1()
        .border_color(hex(LINE))
        .bg(hex(CARD))
}

fn seg_track() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .p(px(3.0))
        .rounded(px(9.0))
        .bg(hex(SEG_TRACK))
        .border_1()
        .border_color(hex(LINE))
}

/// A bot's face as the design draws it in tables: its portrait in a rounded square, or its
/// initial on a cream tile.
fn face_tile(name: &str, portrait: Option<&PathBuf>, size: f32) -> AnyElement {
    let radius = px((size / 4.0).round());
    if let Some(portrait) = portrait {
        return gpui::img(portrait.clone())
            .flex_none()
            .size(px(size))
            .rounded(radius)
            .bg(brand::done())
            .into_any_element();
    }
    div()
        .flex_none()
        .size(px(size))
        .rounded(radius)
        .bg(brand::done())
        .text_color(brand::ink())
        .text_size(px((size * 0.46).round()))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(name.chars().take(1).collect::<String>().to_uppercase())
        .into_any_element()
}

/// How many of `n` faces a stack shows, and the "+N" after them.
fn stack_split(n: usize) -> (usize, usize) {
    if n > STACK { (STACK, n - STACK) } else { (n, 0) }
}

/// Overlapping faces with a ring of the card's color, then a "+N" tile.
fn face_stack(foxes: &[&FoxView]) -> Div {
    let (shown, more) = stack_split(foxes.len());
    let ring = |ix: usize, child: AnyElement| {
        div()
            .flex_none()
            .when(ix > 0, |this| this.ml(px(-6.0)))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(hex(CARD))
            .child(child)
    };
    div()
        .flex()
        .items_center()
        .children(
            foxes
                .iter()
                .take(shown)
                .enumerate()
                .map(|(ix, fox)| ring(ix, face_tile(&fox.name, fox.portrait.as_ref(), 24.0))),
        )
        .when(more > 0, |this| {
            this.child(ring(
                shown,
                div()
                    .size(px(24.0))
                    .rounded(px(6.0))
                    .bg(hex(SEG_ON))
                    .text_color(hex(MUTED))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(format!("+{more}"))
                    .into_any_element(),
            ))
        })
}

/// "Fern", "Fern and Scout", "Fern, Scout and Bram".
fn names_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The note under Saved to: who gets the new skill from the folder, and whether an update
/// reaches them (`updates`: it came from skills.sh or a repository, not a copied folder).
fn saved_note(names: &[String], updates: bool) -> String {
    if names.is_empty() {
        return "No bot gets it yet. You can give it to them on its page.".into();
    }
    let gets = if names.len() == 1 { "gets" } else { "get" };
    let who = names_list(names);
    if !updates {
        return format!(
            "{who} {gets} it from this folder. It is a copy: changing the original folder later doesn't change it."
        );
    }
    let reach = match names.len() {
        1 => "it",
        2 => "both",
        _ => "all of them",
    };
    format!("{who} {gets} it from this folder, so a later update reaches {reach}.")
}

/// A white pill: the design's primary button.
fn pill(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, enabled: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(34.0))
        .px(px(14.0))
        .rounded_full()
        .border_1()
        .border_color(hex(FG))
        .bg(hex(FG))
        .text_color(hex(FIELD))
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
        .when(enabled, |this| this.cursor_pointer().hover(|style| style.opacity(0.9)))
        .when(!enabled, |this| this.opacity(0.45))
}

/// An outlined pill: the design's secondary button.
fn ghost(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, enabled: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(34.0))
        .px(px(12.0))
        .rounded_full()
        .border_1()
        .border_color(hex(LINE))
        .text_color(hex(FG))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
        .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(hex(ROW_HOVER))))
        .when(!enabled, |this| this.opacity(0.45))
}

/// The design's switch: cream with a dark knob when on.
fn toggle(id: impl Into<gpui::ElementId>, on: bool, enabled: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .relative()
        .w(px(32.0))
        .h(px(19.0))
        .rounded_full()
        .bg(hex(if on { 0xFFF5DF } else { TOGGLE_OFF }))
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(if on { 15.0 } else { 2.0 }))
                .size(px(15.0))
                .rounded_full()
                .bg(hex(if on { FIELD } else { MUTED })),
        )
        .when(enabled, |this| this.cursor_pointer())
        .when(!enabled, |this| this.opacity(0.45))
}

/// `2026-12-02T10:00:00Z` → "Dec 2".
fn short_date(stamp: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (month, day) = (stamp.get(5..7)?, stamp.get(8..10)?);
    let month: usize = month.parse().ok()?;
    let day: u32 = day.parse().ok()?;
    let name = MONTHS.get(month.checked_sub(1)?)?;
    (stamp.get(4..5) == Some("-") && (1..=31).contains(&day)).then(|| format!("{name} {day}"))
}

/// What a skills.sh result does, when it is one of Loomfox's preset skills from
/// github.com/loomfoxAI/bots (the app's copy of that list). Other results have no description:
/// `skills find` doesn't print one.
fn found_description(found: &Found) -> Option<&'static str> {
    found
        .source
        .eq_ignore_ascii_case("loomfoxai/bots")
        .then(|| {
            loomfox_core::bots::presets()
                .iter()
                .find(|preset| preset.name.eq_ignore_ascii_case(&found.name))
                .map(|preset| preset.description.as_str())
        })
        .flatten()
}

/// "Changes SKILL.md and scripts/chapters.py." for an update's files (a few, then how many more).
fn changes_sentence(files: &[String]) -> Option<String> {
    const SHOWN: usize = 3;
    if files.is_empty() {
        return None;
    }
    let mut names: Vec<String> = files.iter().take(SHOWN).cloned().collect();
    if files.len() > SHOWN {
        names.push(plural(files.len() - SHOWN, "other file", "other files"));
    }
    Some(format!("Changes {}.", names_list(&names)))
}

/// A diff line's color: added, removed, a hunk header, or plain.
fn diff_line_color(line: &str) -> u32 {
    if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
        FG
    } else if line.starts_with('+') {
        0x7AD9A0
    } else if line.starts_with('-') {
        DANGER
    } else if line.starts_with("@@") {
        0x8AB4FF
    } else {
        MUTED
    }
}

/// A segment: its icon, label, count and whether it is the picked one.
type SegItem = (Option<&'static [u8]>, String, Option<usize>, bool);

impl Shell {
    /// The design's segmented control: a dark track with the picked segment raised. Each item is
    /// an icon, a label and a count (mono, muted). `pick` gets the clicked segment's index.
    fn skill_seg(
        &self,
        id: &'static str,
        items: Vec<SegItem>,
        pick: fn(&mut Shell, usize),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let segments: Vec<AnyElement> = items
            .into_iter()
            .enumerate()
            .map(|(ix, (glyph, label, count, on))| {
                let ink = if on { FG } else { MUTED };
                probed(
                    format!("{id}-{ix}"),
                    div()
                        .id((id, ix))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px(px(11.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hex(ink))
                        .cursor_pointer()
                        .when(on, |this| this.bg(hex(SEG_ON)))
                        .when(!on, |this| this.hover(|style| style.text_color(hex(FG))))
                        .children(glyph.map(|glyph| icon(glyph).size(px(13.0)).text_color(hex(ink))))
                        .child(label)
                        .children(count.map(|count| {
                            div()
                                .font_features(crate::tokens::fonts::numeric())
                                .text_size(px(12.0))
                                .text_color(hex(MUTED))
                                .child(count.to_string())
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            pick(this, ix);
                            cx.notify();
                        })),
                )
            })
            .collect();
        seg_track().children(segments).into_any_element()
    }

    /// Opens a skill's page (Companies › Skills › name).
    pub(in crate::shell) fn open_skill(&mut self, name: String, cx: &mut Context<Self>) {
        self.skl.file = None;
        self.skl.source_view = false;
        self.skl.error = None;
        self.skl.forget_reads();
        self.go(Page::Skill(name), cx);
    }

    /// Check for updates: asks the source of each skills.sh and git skill at the level picked
    /// (one clone per repository, a few at a time).
    pub(in crate::shell) fn check_skill_updates(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else {
            return;
        };
        let level = self.skl.level;
        let skills: Vec<LibrarySkill> = listed(company)
            .filter(|skill| updatable(skill) && level.admits(skill.level))
            .cloned()
            .collect();
        self.check_skills(skills, cx);
    }

    /// Asks the sources of `skills` for newer versions, in the background.
    fn check_skills(&mut self, skills: Vec<LibrarySkill>, cx: &mut Context<Self>) {
        self.skl.error = None;
        if skills.is_empty() {
            self.skl.error = Some("These skills are all local: there is nowhere to check.".into());
            self.skl.checking = false;
            cx.notify();
            return;
        }
        self.skl.checking = true;
        cx.notify();
        let task = cx.background_executor().spawn(async move { skill_library::check_all(&skills) });
        cx.spawn(async move |this, cx| {
            let checks = task.await;
            let _ = this.update(cx, |this, cx| {
                this.skl.checking = false;
                this.skl.checks.extend(checks);
                cx.notify();
            });
        })
        .detach();
    }

    /// Update: installs the skills at `folders` again from where they came from.
    fn update_skills(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else {
            return;
        };
        let Some(home) = skills::home() else {
            self.skl.error = Some("No home folder for the skills library.".into());
            cx.notify();
            return;
        };
        let skills: Vec<LibrarySkill> = company
            .library
            .iter()
            .filter(|skill| folders.contains(&skill.folder))
            .cloned()
            .collect();
        self.skl.updating.extend(folders);
        self.skl.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let path = loomfox_agents::catalog::login_path();
            skills
                .iter()
                .map(|skill| {
                    (
                        skill.folder.clone(),
                        skill_library::update(skill, &home, path.as_deref())
                            .map_err(|e| format!("{}: {e}", skill.name)),
                    )
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut errors = Vec::new();
                for (folder, result) in done {
                    this.skl.updating.remove(&folder);
                    match result {
                        Ok(()) => {
                            this.skl.checks.insert(folder, Ok(None));
                        }
                        Err(error) => errors.push(error),
                    }
                }
                this.skl.error = (!errors.is_empty()).then(|| errors.join(" "));
                this.skl.forget_reads();
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// A worker's switch on a skill's page.
    /// Flips whether bot `fox` gets skill `name`; `on` is what the page showed it flipping to.
    fn give_skill(&mut self, fox: &str, name: &str, level: Level, on: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else {
            return;
        };
        // The page is redrawn from the last refresh, which may not have caught a click made
        // just before; the folder says whether the bot has the skill now.
        let on = match loomfox_core::fox::fox_dir(&company.path, fox) {
            Ok(dir) => skill_library::turned_off(&dir).iter().any(|off| off == name),
            Err(_) => on,
        };
        self.skl.error = skill_library::give(&company.path, fox, name, on).err();
        // Show the switch flipped now; the refresh below catches up with the rest.
        if self.skl.error.is_none()
            && let Some(profile) = self
                .companies
                .get_mut(self.company)
                .and_then(|company| company.profiles.iter_mut().find(|profile| profile.id == fox))
        {
            profile.skills.retain(|(skill, at)| !(skill == name && *at == level));
            if on {
                profile.skills.push((name.to_string(), level));
            }
        }
        self.refresh(cx);
        cx.notify();
    }

    fn remove_company_skill(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.skl.remove.take() else {
            return;
        };
        let Some(company) = self.current_company() else {
            return;
        };
        match skill_library::remove(&company.path, &name) {
            Ok(()) => {
                self.go(Page::Skills, cx);
                self.refresh(cx);
            }
            Err(error) => self.skl.error = Some(error),
        }
        cx.notify();
    }

    /// Gives the library skill `name` to the company or the globe, linked (the default, so it
    /// follows updates) or copied.
    pub(in crate::shell) fn take_library_skill(
        &mut self,
        name: &str,
        level: Level,
        mode: skills::Mode,
        cx: &mut Context<Self>,
    ) {
        let Some(company) = self.current_company() else {
            return;
        };
        let Some(skill) = company.library.iter().find(|skill| skill.name == name && skill.level.is_none()) else {
            return;
        };
        let target = if level == Level::Globe { company.globe.clone() } else { company.path.clone() };
        self.skl.error = skill_library::take(skill, &target, mode).err();
        self.skl.forget_reads();
        self.refresh(cx);
        cx.notify();
    }

    fn open_skill_folder(&mut self, folder: &Path) {
        if cfg!(feature = "screenshot") {
            eprintln!("loomfox: would show {} in Finder", folder.display());
        } else {
            crate::shell::organisms::projects::reveal(folder);
        }
    }

    /// Add skill: opens the dialog on the skills.sh tab, with every worker ticked.
    pub(in crate::shell) fn open_add_skill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else {
            return;
        };
        let give = company
            .profiles
            .iter()
            .filter(|fox| !fox.pending)
            .map(|fox| fox.id.clone())
            .collect();
        let query = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search skills.sh, like \"subtitle\" or \"pdf\"")
                .bare()
        });
        let url = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("https://github.com/owner/skill")
                .bare()
        });
        // Enter searches at once; typing searches after a pause, so each key isn't a search.
        let searched = cx.subscribe(&query, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Submit(_) => this.search_skills(cx),
            InputEvent::Change(_) => {
                let Some(form) = this.skl.add.as_mut() else {
                    return;
                };
                form.typed += 1;
                let typed = form.typed;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SEARCH_PAUSE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.skl.add.as_ref().is_some_and(|form| form.typed == typed) {
                            this.search_skills(cx);
                        }
                    });
                })
                .detach();
            }
        });
        let typed = cx.subscribe(&url, |_, _, _: &InputEvent, cx| cx.notify());
        window.focus(&query.focus_handle(cx), cx);
        self.skl.add = Some(AddForm {
            tab: SKILLS_SH,
            query,
            url,
            folder: None,
            results: None,
            searching: false,
            typed: 0,
            pick: None,
            give,
            busy: false,
            error: None,
            _subscriptions: vec![searched, typed],
        });
        cx.notify();
    }

    /// Searches skills.sh for the dialog's query.
    pub(in crate::shell) fn search_skills(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.skl.add.as_mut() else {
            return;
        };
        let query = form.query.read(cx).text().trim().to_string();
        if query.is_empty() {
            form.results = None;
            form.pick = None;
            form.searching = false;
            cx.notify();
            return;
        }
        let Some(home) = skills::home() else {
            form.error = Some("No home folder for the skills library.".into());
            cx.notify();
            return;
        };
        form.searching = true;
        form.error = None;
        cx.notify();
        let asked = query.clone();
        let task = cx.background_executor().spawn(async move {
            let path = loomfox_agents::catalog::login_path();
            skill_library::find(&home, &query, path.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(form) = this.skl.add.as_mut() else {
                    return;
                };
                // A later search is on its way: this answer is for words no longer typed.
                if form.query.read(cx).text().trim() != asked {
                    return;
                }
                form.searching = false;
                match found {
                    Ok(found) => {
                        form.results = Some(found);
                        form.pick = None;
                    }
                    Err(error) => form.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_skill_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add skill".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.skl.add.as_mut() {
                    form.folder = Some(path);
                    form.error = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The name the dialog's choice adds, if it has one yet.
    fn add_name(&self, form: &AddForm, cx: &gpui::App) -> Option<String> {
        let name = match form.tab {
            SKILLS_SH => form
                .pick
                .and_then(|ix| form.results.as_ref()?.get(ix))
                .map(|found| found.name.clone()),
            GIT_URL => Some(name_from(&form.url.read(cx).text())),
            _ => form
                .folder
                .as_ref()
                .and_then(|folder| folder.file_name())
                .map(|name| name.to_string_lossy().to_string()),
        };
        name.filter(|name| !name.is_empty())
    }

    /// Add skill in the dialog: installs, clones or copies, then turns it off for the workers left
    /// unticked.
    fn submit_add_skill(&mut self, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else {
            return;
        };
        let level = company.path.clone();
        let (on, off): (Vec<String>, Vec<String>) = company
            .profiles
            .iter()
            .filter(|fox| !fox.pending)
            .map(|fox| fox.id.clone())
            .partition(|id| {
                self.skl
                    .add
                    .as_ref()
                    .is_some_and(|form| form.give.contains(id))
            });
        let Some(form) = self.skl.add.as_ref() else {
            return;
        };
        let home = skills::home();
        let job: Box<dyn FnOnce() -> Result<PathBuf, String> + Send> = match form.tab {
            SKILLS_SH => {
                let Some(found) = form
                    .pick
                    .and_then(|ix| form.results.as_ref()?.get(ix))
                    .cloned()
                else {
                    return;
                };
                let Some(home) = home else { return };
                Box::new(move || {
                    let path = loomfox_agents::catalog::login_path();
                    skill_library::add_found(&level, &home, &found, path.as_deref())
                })
            }
            GIT_URL => {
                let url = form.url.read(cx).text().trim().to_string();
                if url.is_empty() {
                    return;
                }
                Box::new(move || skill_library::add_git(&level, &url))
            }
            _ => {
                let Some(folder) = form.folder.clone() else {
                    return;
                };
                Box::new(move || skill_library::add_folder(&level, &folder))
            }
        };
        let company_path = company.path.clone();
        if let Some(form) = self.skl.add.as_mut() {
            form.busy = true;
            form.error = None;
        }
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let added = job()?;
            let name = added
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let name = match name.strip_suffix(".md") {
                Some(stem) if added.is_file() => stem.to_string(),
                _ => name,
            };
            for fox in &on {
                skill_library::give(&company_path, fox, &name, true)?;
            }
            for fox in &off {
                skill_library::give(&company_path, fox, &name, false)?;
            }
            Ok::<_, String>(name)
        });
        cx.spawn(async move |this, cx| {
            let added = task.await;
            let _ = this.update(cx, |this, cx| {
                match added {
                    Ok(_) => {
                        this.skl.add = None;
                        this.refresh(cx);
                    }
                    Err(error) => {
                        if let Some(form) = this.skl.add.as_mut() {
                            form.busy = false;
                            form.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The file a skill page shows, read once.
    fn skill_text(&self, path: &Path) -> Option<String> {
        let mut cache = self.skl.text.borrow_mut();
        if cache.as_ref().map(|(read, _)| read.as_path()) != Some(path) {
            let text = std::fs::metadata(path)
                .ok()
                .filter(|meta| meta.len() <= 256 * 1024)
                .and_then(|_| std::fs::read(path).ok())
                .and_then(|bytes| String::from_utf8(bytes).ok());
            *cache = Some((path.to_path_buf(), text));
        }
        cache.as_ref().and_then(|(_, text)| text.clone())
    }

    fn skill_files(&self, skill: &LibrarySkill) -> Vec<SkillFile> {
        let mut cache = self.skl.files.borrow_mut();
        if cache.as_ref().map(|(folder, _)| folder) != Some(&skill.folder) {
            *cache = Some((skill.folder.clone(), skill_library::files(skill)));
        }
        cache
            .as_ref()
            .map(|(_, files)| files.clone())
            .unwrap_or_default()
    }

    fn skill_check(&self, skill: &LibrarySkill) -> Option<&Result<Option<Update>, String>> {
        self.skl.checks.get(&skill.folder)
    }

    fn skill_update(&self, skill: &LibrarySkill) -> Option<&Update> {
        self.skill_check(skill)
            .and_then(|check| check.as_ref().ok())
            .and_then(|update| update.as_ref())
    }

    /// Companies › Skills: the library table.
    pub(in crate::shell) fn skills_page(
        &self,
        company: &CompanyView,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let all: Vec<&LibrarySkill> = listed(company).collect();
        let at = |level: LevelFilter| all.iter().filter(|skill| level.admits(skill.level)).count();
        let (of_company, of_globe, of_library) =
            (at(LevelFilter::Company), at(LevelFilter::Globe), at(LevelFilter::Library));
        let query = self.skl.search.read(cx).text();
        // The source counts follow the level picked; the search narrows only the rows.
        let at_level: Vec<&LibrarySkill> = all
            .iter()
            .copied()
            .filter(|skill| self.skl.level.admits(skill.level))
            .collect();
        let shown: Vec<&LibrarySkill> = at_level
            .iter()
            .copied()
            .filter(|skill| self.skl.source.admits(&skill.source))
            .filter(|skill| matches_query(skill, &query))
            .collect();

        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(page_title("Skills"))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .text_color(hex(MUTED))
                            .child(subtitle(&company.name, of_company, of_globe, of_library)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .child(probed(
                        "skills-check",
                        ghost(
                            "skills-check",
                            if self.skl.checking { "Checking…" } else { "Check for updates" },
                            !self.skl.checking,
                        )
                        .child(icon(REFRESH_CCW).size(px(13.0)).text_color(hex(FG)))
                        .flex_row_reverse()
                        .when(!self.skl.checking, |this| {
                            this.on_click(cx.listener(|this, _, _, cx| this.check_skill_updates(cx)))
                        }),
                    ))
                    .child(probed(
                        "skills-add",
                        pill("skills-add", "Add skill", true)
                            .child(icon(PLUS).size(px(13.0)).text_color(hex(FIELD)))
                            .flex_row_reverse()
                            .on_click(cx.listener(|this, _, window, cx| this.open_add_skill(window, cx))),
                    )),
            );

        let counts = source_counts(&all, self.skl.level);
        let count = |filter: SourceFilter| {
            SourceFilter::ALL.iter().position(|known| *known == filter).map_or(0, |ix| counts[ix])
        };
        let source_seg = self.skill_seg(
            "skills-source",
            SourceFilter::ALL
                .iter()
                .map(|filter| {
                    let glyph = match filter {
                        SourceFilter::All => None,
                        SourceFilter::SkillsSh => Some(BOX),
                        SourceFilter::Git => Some(GITHUB),
                        SourceFilter::Local => Some(FOLDER),
                    };
                    (
                        glyph,
                        filter.label().to_string(),
                        Some(count(*filter)),
                        self.skl.source == *filter,
                    )
                })
                .collect(),
            |this, ix| this.skl.source = SourceFilter::ALL[ix],
            cx,
        );
        let level_seg = self.skill_seg(
            "skills-level",
            LevelFilter::ALL
                .into_iter()
                .map(|level| (None, level.label().to_string(), None, self.skl.level == level))
                .collect(),
            |this, ix| this.skl.level = LevelFilter::ALL[ix],
            cx,
        );
        let search = probed(
            "skills-search",
            div()
                // Gives way first, so the chips and the level switch stay inside the page.
                .flex_1()
                .min_w(px(180.0))
                .max_w(px(340.0))
                .h(px(36.0))
                .flex()
                .items_center()
                .gap_2()
                .px(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(hex(LINE))
                .bg(hex(FIELD))
                .child(icon(SEARCH).size(px(14.0)).text_color(hex(DIM)))
                .child(div().flex_1().min_w_0().child(self.skl.search.clone()))
                .child(
                    div()
                        .font_family(fonts::SANS).font_features(fonts::numeric())
                        .text_size(px(11.0))
                        .text_color(hex(DIM))
                        .child("/"),
                ),
        );
        let toolbar = div()
            .flex()
            // On a narrow window the level switch moves to its own line instead of past the edge.
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(search)
            .child(div().flex_none().child(source_seg))
            .child(div().flex_none().ml_auto().child(level_seg));

        let mut rows: Vec<AnyElement> = vec![self.library_head()];
        if shown.is_empty() {
            let empty = empty_state(
                &company.name,
                all.len(),
                at_level.len(),
                self.skl.level,
                self.skl.source,
                query.trim(),
                of_library,
            );
            rows.push(self.empty_rows(empty, cx));
        }
        for (ix, skill) in shown.iter().enumerate() {
            rows.push(self.library_row(ix, company, skill, cx));
        }
        let table = card().flex().flex_col().overflow_hidden().children(rows);

        let company_folder = company.path.join("skills");
        let globe_folder = company.globe.join("skills");
        let link = |id: &'static str, label: &'static str, folder: PathBuf, cx: &mut Context<Self>| {
            probed(
                id,
                div()
                    .id(id)
                    .cursor_pointer()
                    .text_color(brand::apricot())
                    .hover(|style| style.text_color(brand::fox_orange()))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, _| this.open_skill_folder(&folder))),
            )
        };
        let footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_1()
            .text_size(px(12.5))
            .text_color(hex(DIM))
            .child(icon(FOLDER).size(px(13.0)).text_color(hex(DIM)).mr_1())
            .child("Every bot gets the")
            .child(link("skills-company-folder", "company's skills", company_folder, cx))
            .child("and the")
            .child(link("skills-globe-folder", "globe's", globe_folder, cx))
            .child("unless it is switched off on the skill's page. Library skills reach a bot once a level takes them.");

        let _ = theme;
        page_scroll(
            "skills-scroll",
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .children(self.update_banner(company, cx))
                .children(self.skl.error.as_ref().map(|error| {
                    div()
                        .text_size(px(13.0))
                        .text_color(hex(DANGER))
                        .child(error.clone())
                }))
                .child(toolbar)
                .child(probed_wide("skills-table", table))
                .child(footer)
                .child(self.skill_diff_dialog(cx)),
        )
    }

    /// The table's empty row: what is empty and buttons for what to do about it.
    fn empty_rows(&self, (line, actions): (String, Vec<EmptyAction>), cx: &mut Context<Self>) -> AnyElement {
        let buttons = actions.into_iter().enumerate().map(|(ix, action)| {
            let id = format!("skills-empty-{ix}");
            probed(
                id.clone(),
                Button::new(gpui::SharedString::from(id), action.label())
                    .variant(if ix == 0 { ButtonVariant::Default } else { ButtonVariant::Outline })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match action {
                            EmptyAction::AddSkill => this.open_add_skill(window, cx),
                            EmptyAction::ShowLibrary => {
                                this.skl.level = LevelFilter::Library;
                                this.skl.source = SourceFilter::All;
                            }
                            EmptyAction::ShowAllSources => this.skl.source = SourceFilter::All,
                            EmptyAction::ClearSearch => {
                                this.skl.search.update(cx, |input, cx| input.set_text("", window, cx));
                            }
                        }
                        cx.notify();
                    })),
            )
        });
        div()
            .px_4()
            .py_6()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .child(div().text_size(px(13.0)).text_color(hex(MUTED)).child(line))
            .child(div().flex().gap_2().children(buttons))
            .into_any_element()
    }

    fn library_head(&self) -> AnyElement {
        let cell = |text: &'static str, width: Option<f32>| {
            let cell = div().child(text);
            match width {
                Some(width) => cell.w(px(width)).flex_none(),
                None => cell.flex_1().min_w_0(),
            }
        };
        div()
            .h(px(34.0))
            .flex()
            .items_center()
            .gap(px(COL_GAP))
            .px_4()
            .border_b_1()
            .border_color(hex(LINE))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hex(MUTED))
            .child(cell("Skill", None))
            .child(cell("Source", Some(SOURCE_W)))
            .child(cell("Version", Some(VERSION_W)))
            .child(cell("Used by", Some(USED_W)))
            .child(cell("Level", Some(LEVEL_W)))
            .child(div().w(px(18.0)).flex_none())
            .into_any_element()
    }

    fn library_row(
        &self,
        ix: usize,
        company: &CompanyView,
        skill: &LibrarySkill,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let users = users(company, skill);
        let updating = self.skl.updating.contains(&skill.folder);
        let update_line = if updating {
            Some(div().text_size(px(12.0)).text_color(hex(MUTED)).child("updating…"))
        } else {
            match self.skill_check(skill) {
                Some(Ok(Some(update))) => Some(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(brand::apricot())
                        .child(icon(ARROW_UP).size(px(11.0)).text_color(brand::apricot()))
                        .child(update_short(update)),
                ),
                Some(Err(_)) => Some(
                    div()
                        .text_size(px(12.0))
                        .text_color(hex(DIM))
                        .child("couldn't check"),
                ),
                _ => None,
            }
        };
        let used: AnyElement = if skill.level.is_none() {
            // Only in the library: no bot has it until a level takes it.
            let name = skill.name.clone();
            probed(
                format!("skill-take-{}", skill.name),
                Button::new(("skill-take", ix), "Add to company")
                    .variant(ButtonVariant::Outline)
                    .size(crate::ui::button::ButtonSize::Xs)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.take_library_skill(&name, Level::Company, skills::Mode::Link, cx);
                    })),
            )
        } else if users.is_empty() {
            div()
                .text_size(px(12.5))
                .text_color(hex(DIM))
                .child("No bots yet")
                .into_any_element()
        } else {
            face_stack(&users).into_any_element()
        };
        let version = version_text(skill);
        let version = if version.starts_with("edited") || version == "—" {
            div().text_size(px(12.5)).text_color(hex(MUTED)).child(version)
        } else {
            div()
                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                .text_size(px(12.5))
                .text_color(hex(FG))
                .truncate()
                .child(version)
        };
        let globe = skill.level != Some(Level::Company);
        let level = div()
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(px(13.0))
            .text_color(hex(if globe { MUTED } else { FG }))
            .child(
                icon(level_icon(skill.level))
                    .size(px(13.0))
                    .text_color(hex(if globe { MUTED } else { FG })),
            )
            .child(level_label(skill.level));
        let tip = match skill.level {
            Some(Level::Globe) => Some("Set on your globe. Every company gets it."),
            None => Some("On this computer, in an agent's skills folder. No bot has it until the company or the globe takes it."),
            _ => None,
        };
        let level: AnyElement = match tip {
            Some(tip) => Tooltip::new(("skill-level-tip", ix), tip).trigger(level).into_any_element(),
            None => level.into_any_element(),
        };
        let name = skill.name.clone();
        probed_wide(
            format!("skill-row-{}", skill.name),
            div()
                .id(("skill-row", ix))
                .min_h(px(58.0))
                .flex()
                .items_center()
                .gap(px(COL_GAP))
                .px_4()
                .py(px(9.0))
                .when(ix > 0, |this| this.border_t_1().border_color(hex(DIVIDER)))
                .cursor_pointer()
                .hover(|style| style.bg(hex(ROW_HOVER)))
                .on_click(cx.listener(move |this, _, _, cx| this.open_skill(name.clone(), cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hex(FG))
                                .truncate()
                                .child(skill.name.clone()),
                        )
                        .children(skill.description.as_ref().map(|text| {
                            div()
                                .text_size(px(12.5))
                                .text_color(hex(MUTED))
                                .truncate()
                                .child(text.clone())
                        })),
                )
                .child(
                    div()
                        .w(px(SOURCE_W))
                        .flex_none()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            icon(source_icon(&skill.source))
                                .size(px(14.0))
                                .text_color(hex(FG)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(hex(FG))
                                        .child(skill.source.label()),
                                )
                                .child(
                                    div()
                                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                        .text_size(px(12.0))
                                        .text_color(hex(DIM))
                                        .truncate()
                                        .child(source_detail(skill)),
                                ),
                        ),
                )
                .child(
                    div()
                        .w(px(VERSION_W))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(version)
                        .children(update_line),
                )
                .child(div().w(px(USED_W)).flex_none().child(used))
                .child(div().w(px(LEVEL_W)).flex_none().child(level))
                .child(
                    div().w(px(18.0)).flex_none().child(
                        icon(CHEVRON_RIGHT)
                            .size(px(14.0))
                            .text_color(hex(DIM)),
                    ),
                ),
        )
    }

    /// The notice above the table once Check for updates has answered.
    fn update_banner(&self, company: &CompanyView, cx: &mut Context<Self>) -> Option<AnyElement> {
        let skills: Vec<&LibrarySkill> = listed(company).collect();
        let updates: Vec<(&LibrarySkill, &Update)> = skills
            .iter()
            .filter_map(|skill| self.skill_update(skill).map(|update| (*skill, update)))
            .collect();
        let failed: Vec<&str> = skills
            .iter()
            .filter(|skill| matches!(self.skill_check(skill), Some(Err(_))))
            .map(|skill| skill.name.as_str())
            .collect();
        let checked = skills.iter().any(|skill| self.skill_check(skill).is_some());
        if !checked && !self.skl.checking {
            return None;
        }
        let banner = div()
            .flex()
            .items_center()
            .gap_3()
            .px(px(14.0))
            .py(px(9.0))
            .rounded(px(12.0))
            .border_1()
            .text_size(px(13.5));
        let failed_line =
            (!failed.is_empty()).then(|| format!("Couldn't check {}.", failed.join(", ")));
        if updates.is_empty() {
            let line = match (self.skl.checking, &failed_line) {
                (true, _) => "Checking for updates…".to_string(),
                (false, None) => "Every skill is up to date.".to_string(),
                (false, Some(line)) => format!("Everything else is up to date. {line}"),
            };
            return Some(probed_wide(
                "skills-updates",
                banner
                    .border_color(hex(LINE))
                    .text_color(hex(MUTED))
                    .child(
                        icon(if self.skl.checking { REFRESH_CCW } else { CHECK })
                            .size(px(14.0))
                            .text_color(hex(MUTED)),
                    )
                    .child(line),
            ));
        }
        let folders: Vec<PathBuf> = updates
            .iter()
            .map(|(skill, _)| skill.folder.clone())
            .collect();
        let busy = folders
            .iter()
            .any(|folder| self.skl.updating.contains(folder));
        let label = match updates.len() {
            1 => "Update".to_string(),
            2 => "Update both".to_string(),
            n => format!("Update all {n}"),
        };
        let details = updates
            .iter()
            .map(|(skill, update)| update_sentence(&skill.name, update))
            .chain(failed_line)
            .collect::<Vec<_>>()
            .join(" ");
        let review = folders.clone();
        Some(probed_wide(
            "skills-updates",
            banner
                .border_color(hex(NOTICE_LINE))
                .bg(hex(NOTICE_BG))
                .child(icon(ARROW_UP).size(px(16.0)).text_color(brand::apricot()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap_x_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hex(FG))
                                .child(format!(
                                    "{} {} updates.",
                                    plural(updates.len(), "skill", "skills"),
                                    if updates.len() == 1 { "has" } else { "have" }
                                )),
                        )
                        .child(div().text_color(hex(MUTED)).child(details)),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_2()
                        .child(probed(
                            "skills-review",
                            ghost("skills-review", "Review changes", true)
                                .h(px(32.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.skl.diff = Some(review.clone());
                                    cx.notify();
                                })),
                        ))
                        .child(probed(
                            "skills-update-all",
                            pill(
                                "skills-update-all",
                                if busy { "Updating…".to_string() } else { label },
                                !busy,
                            )
                            .h(px(32.0))
                            .when(!busy, |this| {
                                this.on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_skills(folders.clone(), cx)
                                }))
                            }),
                        )),
                ),
        ))
    }
}


const SOURCE_W: f32 = 232.0;
const VERSION_W: f32 = 120.0;
const USED_W: f32 = 128.0;
const LEVEL_W: f32 = 92.0;
const COL_GAP: f32 = 18.0;

/// `SKILL.md`'s front matter (between `---` lines) and the rest.
fn split_front_matter(text: &str) -> (Option<&str>, &str) {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (None, text);
    };
    match rest.find("\n---") {
        Some(end) => {
            let body = &rest[end + 4..];
            let body = body.split_once('\n').map(|(_, body)| body).unwrap_or("");
            (Some(&rest[..end]), body)
        }
        None => (None, text),
    }
}

/// A card's title row: the title, and an aside on the right.
fn card_title(title: impl Into<String>, aside: Option<String>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hex(FG))
                .child(title.into()),
        )
        .children(aside.map(|aside| {
            div()
                .font_features(crate::tokens::fonts::numeric())
                .text_size(px(12.0))
                .text_color(hex(MUTED))
                .child(aside)
        }))
}

/// One line of the Source card: a 92px label, then its value.
fn fact(label: &'static str, value: impl IntoElement) -> Div {
    div()
        .flex()
        .gap_3()
        .text_size(px(13.0))
        .child(
            div()
                .w(px(92.0))
                .flex_none()
                .text_color(hex(MUTED))
                .child(label),
        )
        .child(div().flex_1().min_w_0().text_color(hex(FG)).child(value))
}

/// A page's serif title, as the boards draw it.
fn page_title(text: impl Into<String>) -> Div {
    div()
        .text_size(px(32.0))
        .line_height(px(34.0))
        .font_family(fonts::headline())
        .text_color(brand::done())
        .child(text.into())
}

/// Whether `skill` matches the search: its name or what it does contains `query` (lowercase).
fn matches_query(skill: &LibrarySkill, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let query = query.as_str();
    query.is_empty()
        || skill.name.to_lowercase().contains(query)
        || skill
            .description
            .as_ref()
            .is_some_and(|text| text.to_lowercase().contains(query))
}

impl Shell {
    /// Companies › Skills › a skill: its files and SKILL.md, its source and its bots.
    pub(in crate::shell) fn skill_page(
        &self,
        company: &CompanyView,
        name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(skill) = listed(company).find(|skill| skill.name == name) else {
            return page_scroll(
                "skill-scroll",
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(self.skill_crumbs(name, cx))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .text_color(hex(MUTED))
                            .child("This skill isn't in the company or the globe any more."),
                    ),
            );
        };
        let users = users(company, skill);
        let workers: Vec<&FoxView> = company.profiles.iter().filter(|fox| !fox.pending).collect();
        let update = self.skill_update(skill).cloned();
        let updating = self.skl.updating.contains(&skill.folder);

        let mut actions: Vec<AnyElement> = Vec::new();
        if skill.level.is_none() {
            for (id, label, level) in [
                ("skill-take-globe", "Add to globe", Level::Globe),
                ("skill-take-company", "Add to company", Level::Company),
            ] {
                let name = skill.name.clone();
                actions.push(probed(
                    id,
                    Button::new(id, label)
                        .variant(if level == Level::Company { ButtonVariant::Default } else { ButtonVariant::Outline })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.take_library_skill(&name, level, skills::Mode::Link, cx)
                        })),
                ));
            }
        }
        if skill.level == Some(Level::Company) {
            let name = skill.name.clone();
            actions.push(probed(
                "skill-remove",
                ghost("skill-remove", "Remove", true)
                    .text_color(hex(DANGER))
                    .border_color(hex(DANGER_LINE))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.skl.remove = Some(name.clone());
                        cx.notify();
                    })),
            ));
        }
        let folder = skill.folder.clone();
        actions.push(probed(
            "skill-open-folder",
            ghost("skill-open-folder", "Open folder", true)
                .on_click(cx.listener(move |this, _, _, _| this.open_skill_folder(&folder))),
        ));
        if let Some(update) = &update {
            let folder = skill.folder.clone();
            let label = match (updating, update.version.as_deref()) {
                (true, _) => "Updating…".to_string(),
                (false, Some(version)) => format!("Update to {version}"),
                (false, None) => "Update".to_string(),
            };
            actions.push(probed(
                "skill-update",
                pill("skill-update", label, !updating)
                    .child(icon(ARROW_UP).size(px(13.0)).text_color(hex(FIELD)))
                    .flex_row_reverse()
                    .when(!updating, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| {
                            this.update_skills(vec![folder.clone()], cx)
                        }))
                    }),
            ));
        } else if updatable(skill) {
            actions.push(probed(
                "skill-check",
                ghost(
                    "skill-check",
                    if self.skl.checking { "Checking…" } else { "Check for updates" },
                    !self.skl.checking,
                )
                .child(icon(REFRESH_CCW).size(px(13.0)).text_color(hex(FG)))
                .flex_row_reverse()
                .when(!self.skl.checking, |this| {
                    let skill = skill.clone();
                    this.on_click(cx.listener(move |this, _, _, cx| this.check_skills(vec![skill.clone()], cx)))
                }),
            ));
        }

        let dot = || div().text_color(hex(DOT)).child("·");
        let meta = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .text_size(px(13.5))
            .text_color(hex(MUTED))
            .children(skill.description.clone().map(|text| div().child(text)))
            .when(skill.description.is_some(), |this| this.child(dot()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_color(hex(FG))
                    .child(icon(level_icon(skill.level)).size(px(13.0)).text_color(hex(FG)))
                    .child(format!("{} skill", level_label(skill.level))),
            )
            .child(dot())
            .child(div().child(if skill.level.is_none() {
                "No bot has it yet".to_string()
            } else {
                format!("Used by {} of {}", users.len(), plural(workers.len(), "bot", "bots"))
            }));
        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .min_w_0()
                    .child(page_title(skill.name.clone()))
                    .child(meta),
            )
            .child(div().flex().flex_none().gap_2().children(actions));

        let files = self.skill_files(skill);
        let picked = self
            .skl
            .file
            .clone()
            .filter(|file| files.iter().any(|f| &f.path == file))
            .or_else(|| {
                files
                    .iter()
                    .find(|file| file.path.ends_with(".md"))
                    .map(|file| file.path.clone())
            })
            .or_else(|| files.first().map(|file| file.path.clone()));

        let file_rows: Vec<AnyElement> = files
            .iter()
            .enumerate()
            .map(|(ix, file)| {
                let on = picked.as_deref() == Some(file.path.as_str());
                let path = file.path.clone();
                probed(
                    format!("skill-file-{ix}"),
                    div()
                        .id(("skill-file", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .text_size(px(12.5))
                        .text_color(hex(if on { FG } else { MUTED }))
                        .when(on, |this| this.bg(hex(DIVIDER)))
                        .when(!on, |this| this.hover(|style| style.bg(hex(ROW_HOVER))))
                        .child(
                            icon(if file.path.ends_with(".md") { FILE_TEXT } else { FILE })
                                .size(px(13.0))
                                .text_color(hex(if on { FG } else { MUTED })),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(file.path.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.skl.file = Some(path.clone());
                            this.skl.source_view = false;
                            cx.notify();
                        })),
                )
            })
            .collect();
        let file_note = if skill.level.is_none() {
            "This computer's copy. Adding it to a level links here, so an update reaches every bot that has it."
        } else if skill.linked {
            "Bots get this folder through a link, so an update reaches all of them at once."
        } else if skill.copy_of.is_some() && updatable(skill) {
            "A copy of a skill on this computer, with the same files: updating updates that one, then copies it over this one, unless this copy was changed."
        } else if skill.copy_of.is_some() {
            "A copy of a skill on this computer, with the same files. It stays as it is when that one changes."
        } else {
            "The company's own copy: every bot reads it from this folder."
        };
        let files_column = div()
            .w(px(236.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_px()
            .px_2()
            .py_3()
            .bg(hex(FILES_BG))
            .border_r_1()
            .border_color(hex(DIVIDER))
            .child(
                div()
                    .px_2()
                    .pt_0p5()
                    .pb_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(FG))
                    .child("Files")
                    .child(
                        div()
                            .font_features(crate::tokens::fonts::numeric())
                            .font_weight(FontWeight::NORMAL)
                            .text_size(px(12.0))
                            .text_color(hex(DIM))
                            .child(files.len().to_string()),
                    ),
            )
            .children(file_rows)
            .child(div().flex_1().min_h(px(16.0)))
            .child(
                div()
                    .p_2()
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(hex(DIM))
                    .child(file_note),
            );

        let viewer = self.skill_viewer(skill, picked.as_deref(), cx);
        let files_card = probed_wide(
            "skill-viewer",
            card()
                .flex()
                .items_stretch()
                .overflow_hidden()
                .min_h(px(420.0))
                .child(files_column)
                .child(viewer),
        );
        let side = div()
            .w(px(384.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(self.skill_source_card(skill, update.as_ref(), cx))
            .child(self.skill_workers_card(company, skill, &workers, cx));

        let _ = theme;
        page_scroll(
            "skill-scroll",
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(self.skill_crumbs(&skill.name, cx))
                .child(header)
                .children(self.skl.error.as_ref().map(|error| {
                    div()
                        .text_size(px(13.0))
                        .text_color(hex(DANGER))
                        .child(error.clone())
                }))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(18.0))
                        // The file takes what is left, so the side cards stay in the window.
                        .child(div().flex_1().min_w_0().child(files_card))
                        .child(side),
                )
                .child(self.skill_diff_dialog(cx)),
        )
    }

    fn skill_crumbs(&self, name: &str, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(px(13.0))
            .child(probed(
                "skill-crumb",
                div()
                    .id("skill-crumb")
                    .cursor_pointer()
                    .text_color(hex(MUTED))
                    .hover(|style| style.text_color(hex(FG)))
                    .child("Skills")
                    .on_click(cx.listener(|this, _, _, cx| this.go(Page::Skills, cx))),
            ))
            .child(icon(CHEVRON_RIGHT).size(px(12.0)).text_color(hex(DIM)))
            .child(div().text_color(hex(FG)).child(name.to_string()))
    }

    /// The open file: SKILL.md rendered (front matter apart), or any file's text.
    fn skill_viewer(&self, skill: &LibrarySkill, file: Option<&str>, cx: &mut Context<Self>) -> Div {
        let panel = div().flex_1().min_w_0().flex().flex_col().px(px(26.0)).py(px(18.0));
        let Some(file) = file else {
            return panel
                .text_size(px(13.0))
                .text_color(hex(MUTED))
                .child("No files.");
        };
        let path = if skill.folder.is_file() {
            skill.folder.clone()
        } else {
            skill.folder.join(file)
        };
        let markdown = file.ends_with(".md");
        let source_view = self.skl.source_view || !markdown;
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .mb_3()
            .child(
                div()
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_size(px(12.0))
                    .text_color(hex(MUTED))
                    .truncate()
                    .child(file.to_string()),
            )
            .when(markdown, |this| {
                this.child(self.skill_seg(
                    "skill-view",
                    vec![
                        (None, "Preview".to_string(), None, !self.skl.source_view),
                        (None, "Source".to_string(), None, self.skl.source_view),
                    ],
                    |this, ix| this.skl.source_view = ix == 1,
                    cx,
                ))
            });
        let body = match self.skill_text(&path) {
            None => div()
                .text_size(px(13.0))
                .text_color(hex(MUTED))
                .child("This file is too large or isn't text."),
            Some(text) if source_view => div()
                .flex()
                .flex_col()
                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                .text_size(px(12.5))
                .text_color(hex(0xD9D8D6))
                .children(
                    text.lines()
                        .take(2000)
                        .map(|line| div().min_h(px(18.0)).child(line.to_string())),
                ),
            Some(text) => {
                let (front, rest) = split_front_matter(&text);
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_size(px(13.5))
                    .text_color(hex(0xD9D8D6))
                    .children(front.map(|front| {
                        let line = |text: String| div().child(text);
                        div()
                            .mb_2()
                            .flex()
                            .flex_col()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(hex(DIVIDER))
                            .bg(hex(FRONT_BG))
                            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                            .text_size(px(12.5))
                            .line_height(px(20.0))
                            .text_color(hex(MUTED))
                            .child(line("---".into()))
                            .children(front.lines().map(|text| match text.split_once(':') {
                                Some((key, value)) if !key.starts_with(' ') && !key.is_empty() => div()
                                    .flex()
                                    .child(div().text_color(brand::apricot()).child(format!("{key}:")))
                                    .child(div().flex_1().min_w_0().child(value.to_string())),
                                _ => line(text.to_string()),
                            }))
                            .child(line("---".into()))
                    }))
                    .children(crate::shell::organisms::markdown::render_text_compact(
                        rest, "skill-md", cx,
                    ))
            }
        };
        panel.child(head).child(body)
    }

    fn skill_source_card(
        &self,
        skill: &LibrarySkill,
        update: Option<&Update>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mono_text = |text: String, color: u32| {
            div()
                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                .text_size(px(12.5))
                .text_color(hex(color))
                .child(text)
        };
        let mut facts = div().flex().flex_col().gap(px(7.0)).child(fact(
            "From",
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(icon(source_icon(&skill.source)).size(px(14.0)).text_color(hex(FG)))
                .child(skill.source.label()),
        ));
        if let Some(key) = skill.key() {
            facts = facts.child(fact("Key", mono_text(key, FG)));
        }
        let commit = match &skill.source {
            Source::SkillsSh { commit, .. } if !commit.is_empty() => Some(commit.clone()),
            _ => skill.commit.clone(),
        };
        if skill.version.is_some() || commit.is_some() {
            facts = facts.child(fact(
                "Version",
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x_2()
                    .children(skill.version.clone().map(|version| mono_text(version, FG)))
                    .children(commit.map(|commit| {
                        mono_text(format!("commit {}", commit.chars().take(7).collect::<String>()), DIM)
                    })),
            ));
        } else if let Some(at) = skill.edited {
            facts = facts.child(fact(
                "Edited",
                loomfox_core::time::ago(at, loomfox_core::time::now_secs()),
            ));
        }
        if let Source::SkillsSh { installed_at, .. } = &skill.source
            && let Some(date) = short_date(installed_at)
        {
            facts = facts.child(fact("Installed", date));
        }
        facts = facts.child(fact(
            "Folder",
            mono_text(short_path(&skill.entry), MUTED).text_size(px(12.0)).line_height(px(18.0)),
        ));
        if let Some(original) = &skill.copy_of {
            facts = facts.child(fact(
                "Copy of",
                mono_text(short_path(original), MUTED).text_size(px(12.0)).line_height(px(18.0)),
            ));
        }
        if skill.linked {
            facts = facts.child(fact(
                "Links to",
                mono_text(short_path(&skill.folder), MUTED).text_size(px(12.0)).line_height(px(18.0)),
            ));
        }

        let status = div()
            .pt_3()
            .border_t_1()
            .border_color(hex(DIVIDER))
            .flex()
            .flex_col()
            .gap(px(6.0));
        let status = if self.skl.updating.contains(&skill.folder) {
            status.text_size(px(13.0)).text_color(hex(MUTED)).child("Updating…")
        } else {
            match (self.skill_check(skill), update) {
                (_, Some(update)) => {
                    let headline = match (update.version.as_deref(), update.behind) {
                        (Some(version), _) => format!("{version} is available"),
                        (None, Some(commits)) => format!("{} behind", plural(commits, "commit", "commits")),
                        (None, None) => "An update is available".to_string(),
                    };
                    let folder = skill.folder.clone();
                    status
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(brand::apricot())
                                .child(icon(ARROW_UP).size(px(12.0)).text_color(brand::apricot()))
                                .child(headline),
                        )
                        .children(changes_sentence(&update.files).map(|line| {
                            div()
                                .text_size(px(12.5))
                                .line_height(px(19.0))
                                .text_color(hex(MUTED))
                                .child(line)
                        }))
                        .when(!update.diff.is_empty(), |this| {
                            this.child(probed(
                                "skill-diff",
                                div()
                                    .id("skill-diff")
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .text_color(brand::apricot())
                                    .hover(|style| style.text_color(brand::fox_orange()))
                                    .child("See the diff")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.skl.diff = Some(vec![folder.clone()]);
                                        cx.notify();
                                    })),
                            ))
                        })
                }
                (Some(Ok(None)), None) => status.text_size(px(13.0)).text_color(hex(MUTED)).child("Up to date."),
                (Some(Err(error)), None) => status
                    .text_size(px(13.0))
                    .text_color(hex(DANGER))
                    .child(format!("Couldn't check: {error}")),
                (None, None) if !updatable(skill) => status
                    .text_size(px(13.0))
                    .text_color(hex(MUTED))
                    .child(no_check_note(skill)),
                (None | Some(Ok(Some(_))), None) => status
                    .text_size(px(13.0))
                    .text_color(hex(MUTED))
                    .child("Not checked yet."),
            }
        };
        card()
            .flex()
            .flex_col()
            .gap_3()
            .px_4()
            .py(px(14.0))
            .child(card_title("Source", None))
            .child(facts)
            .child(status)
    }

    fn skill_workers_card(
        &self,
        company: &CompanyView,
        skill: &LibrarySkill,
        workers: &[&FoxView],
        cx: &mut Context<Self>,
    ) -> Div {
        if skill.level.is_none() {
            let name = skill.name.clone();
            return card()
                .flex()
                .flex_col()
                .gap_3()
                .px(px(14.0))
                .py_3()
                .child(card_title("Bots with this skill", Some(format!("0 of {}", workers.len()))))
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(19.0))
                        .text_color(hex(MUTED))
                        .child("It is in your skills library only. Add it to the company and every bot there gets it; add it to the globe and every company's bots do. It is linked, so updates reach them."),
                )
                .child(probed(
                    "skill-copy-company",
                    Button::new("skill-copy-company", "Copy to the company instead")
                        .variant(ButtonVariant::Outline)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.take_library_skill(&name, Level::Company, skills::Mode::Copy, cx)
                        })),
                ));
        }
        let have = users(company, skill).len();
        let card = card().flex().flex_col().overflow_hidden().child(
            card_title("Bots with this skill", Some(format!("{have} of {}", workers.len())))
                .px(px(14.0))
                .pt_3()
                .pb_2(),
        );
        if workers.is_empty() {
            return card.child(
                div()
                    .px(px(14.0))
                    .pb_3()
                    .text_size(px(13.0))
                    .text_color(hex(MUTED))
                    .child("No bots yet."),
            );
        }
        card.children(workers.iter().enumerate().map(|(ix, fox)| {
            let own = own_copy(fox, &skill.name);
            let on = own
                || fox
                    .skills
                    .iter()
                    .any(|(name, level)| name == &skill.name && Some(*level) == skill.level);
            let line = if own {
                "has its own copy".to_string()
            } else {
                let role = fox.role.clone().unwrap_or_default();
                match &fox.paused_reason {
                    Some(_) if role.is_empty() => "paused".into(),
                    Some(_) => format!("{role} · paused"),
                    None => role,
                }
            };
            let (id, name, level) = (fox.id.clone(), skill.name.clone(), skill.level.unwrap_or(Level::Company));
            let enabled = !own && skill.level != Some(Level::Fox);
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(14.0))
                .py_2()
                .border_t_1()
                .border_color(hex(DIVIDER))
                .child(face_tile(&fox.name, fox.portrait.as_ref(), 24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(hex(FG))
                                .truncate()
                                .child(fox.name.clone()),
                        )
                        .when(!line.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(hex(MUTED))
                                    .truncate()
                                    .child(line),
                            )
                        }),
                )
                .child(probed(
                    format!("skill-give-{}", fox.id),
                    toggle(("skill-give", ix), on, enabled).when(enabled, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| {
                            this.give_skill(&id, &name, level, !on, cx)
                        }))
                    }),
                ))
        }))
    }

    /// "Remove skill?"
    pub(in crate::shell) fn skill_remove_dialog(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let skill = self.skl.remove.as_ref().and_then(|name| {
            self.current_company().and_then(|company| {
                company
                    .library
                    .iter()
                    .find(|skill| &skill.name == name && skill.level == Some(Level::Company))
            })
        });
        let line = match skill {
            Some(skill) if skill.linked => format!(
                "Removes the link from the company's skills. The skill stays in {}.",
                short_path(&skill.folder)
            ),
            Some(skill) => format!(
                "Deletes {}. Every bot of the company loses it.",
                short_path(&skill.entry)
            ),
            None => String::new(),
        };
        Dialog::new("skill-remove", skill.is_some())
            .width(px(440.0))
            .title(format!(
                "Remove {}?",
                self.skl.remove.clone().unwrap_or_default()
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.skl.remove = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(line),
            )
            .footer(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("skill-remove-cancel", "Cancel")
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.skl.remove = None;
                                cx.notify();
                            })),
                    )
                    .child(probed(
                        "skill-remove-confirm",
                        Button::new("skill-remove-confirm", "Remove")
                            .variant(ButtonVariant::Destructive)
                            .on_click(cx.listener(|this, _, _, cx| this.remove_company_skill(cx))),
                    )),
            )
            .into_any_element()
    }

    /// Add skill: a sheet from the top over the dimmed library. skills.sh, a git URL or a
    /// folder; who gets it; where it is saved.
    pub(in crate::shell) fn skill_add_dialog(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(form) = self.skl.add.as_ref() else {
            return Modal::new("skill-add", false).into_any_element();
        };
        let Some(company) = self.current_company() else {
            return div().into_any_element();
        };
        let tabs = self.skill_seg(
            "skill-add-tab",
            [(BOX, "skills.sh"), (GITHUB, "GitHub URL"), (FOLDER, "Local folder")]
                .into_iter()
                .enumerate()
                .map(|(ix, (glyph, label))| (Some(glyph), label.to_string(), None, form.tab == ix))
                .collect(),
            |this, ix| {
                if let Some(form) = this.skl.add.as_mut() {
                    form.tab = ix;
                    form.error = None;
                }
            },
            cx,
        );
        let field = |focused: bool| {
            div()
                .w_full()
                .h(px(36.0))
                .flex()
                .items_center()
                .gap_2()
                .px(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(hex(if focused { PICKED_LINE } else { LINE }))
                .bg(hex(FIELD))
        };
        let source: AnyElement = match form.tab {
            SKILLS_SH => self.skills_sh_tab(company, form, field(true), cx),
            GIT_URL => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    field(true)
                        .child(icon(GITHUB).size(px(14.0)).text_color(hex(DIM)))
                        .child(div().flex_1().min_w_0().child(form.url.clone())),
                )
                .child(div().text_size(px(12.0)).text_color(hex(DIM)).child(
                    "A repository with SKILL.md at its top. Loomfox clones it into the company's skills; update it later with git pull in its folder.",
                ))
                .into_any_element(),
            _ => div()
                .flex()
                .items_center()
                .gap_3()
                .child(probed(
                    "skill-add-choose",
                    ghost("skill-add-choose", "Choose folder…", true)
                        .child(icon(FOLDER).size(px(13.0)).text_color(hex(FG)))
                        .flex_row_reverse()
                        .on_click(cx.listener(|this, _, window, cx| this.choose_skill_folder(window, cx))),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(hex(MUTED))
                        .truncate()
                        .child(match &form.folder {
                            Some(folder) => short_path(folder),
                            None => "A folder with a SKILL.md. Loomfox copies it into the company's skills.".into(),
                        }),
                )
                .into_any_element(),
        };

        let workers: Vec<&FoxView> = company.profiles.iter().filter(|fox| !fox.pending).collect();
        let give = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .children(workers.iter().enumerate().map(|(ix, fox)| {
                let on = form.give.contains(&fox.id);
                let id = fox.id.clone();
                probed(
                    format!("skill-add-give-{}", fox.id),
                    div()
                        .id(("skill-add-give", ix))
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .pl(px(6.0))
                        .pr(px(9.0))
                        .py_1()
                        .rounded(px(9.0))
                        .border_1()
                        .border_color(hex(if on { PICKED_LINE } else { LINE }))
                        .bg(hex(if on { PICKED_BG } else { FRONT_BG }))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hex(if on { FG } else { MUTED }))
                        .cursor_pointer()
                        .child(
                            div()
                                .size(px(15.0))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if on { brand::done() } else { hex(RADIO_OFF) })
                                .when(on, |this| {
                                    this.bg(brand::done())
                                        .child(icon(CHECK).size(px(10.0)).text_color(hex(FIELD)))
                                }),
                        )
                        .child(face_tile(&fox.name, fox.portrait.as_ref(), 20.0))
                        .child(fox.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.skl.add.as_mut()
                                && !form.give.remove(&id)
                            {
                                form.give.insert(id.clone());
                            }
                            cx.notify();
                        })),
                )
            }));

        let name = self.add_name(form, cx);
        let taken = name.as_ref().is_some_and(|name| {
            company
                .library
                .iter()
                .any(|skill| skill.level == Some(Level::Company) && &skill.name == name)
        });
        let saved = match &name {
            Some(name) => format!("{}'s skills › {name}", company.name),
            None => format!("{}'s skills", company.name),
        };
        let given: Vec<String> = workers
            .iter()
            .filter(|fox| form.give.contains(&fox.id))
            .map(|fox| fox.name.clone())
            .collect();
        let note = saved_note(&given, form.tab != LOCAL_FOLDER);
        let heading = |text: &'static str| {
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hex(FG))
                .child(text)
        };

        let summary = match (&name, form.tab) {
            (Some(name), SKILLS_SH) => format!("{name} from skills.sh"),
            (Some(name), GIT_URL) => format!(
                "{name} from {}",
                skill_library::short_url(form.url.read(cx).text().trim())
            ),
            (Some(name), _) => format!("{name} from a folder"),
            (None, _) => String::new(),
        };
        let ready = name.is_some() && !taken && !form.busy;
        let busy = form.busy;
        let error = form
            .error
            .clone()
            .or_else(|| taken.then(|| "The company already has a skill of that name.".into()));

        let panel = div()
            .mt(px(44.0))
            .mx_auto()
            .w(px(800.0))
            .flex()
            .flex_col()
            .bg(hex(CARD))
            .border_1()
            .border_t_0()
            .border_color(hex(LINE))
            .rounded_b(px(14.0))
            .shadow_2xl()
            .child(
                div()
                    .px(px(24.0))
                    .pt(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(24.0))
                                    .font_family(fonts::headline())
                                    .text_color(brand::done())
                                    .child(format!("Add a skill to {}", company.name)),
                            )
                            .child(
                                div()
                                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                    .text_size(px(11.0))
                                    .text_color(hex(DIM))
                                    .child("esc"),
                            ),
                    )
                    .child(div().flex().child(tabs))
                    .child(source),
            )
            .child(
                div()
                    .mx(px(24.0))
                    .mt_2()
                    .pt(px(14.0))
                    .border_t_1()
                    .border_color(hex(DIVIDER))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .child(heading("Give it to"))
                            .child(div().text_size(px(12.5)).text_color(hex(DIM)).child(format!(
                                "{} of {} · you can change this later",
                                given.len(),
                                plural(workers.len(), "bot", "bots")
                            ))),
                    )
                    .child(if workers.is_empty() {
                        div()
                            .text_size(px(13.0))
                            .text_color(hex(MUTED))
                            .child("No bots yet: every bot you hire gets it.")
                    } else {
                        give
                    }),
            )
            .child(
                div()
                    .mx(px(24.0))
                    .mt(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(heading("Saved to"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px(px(10.0))
                            .py_2()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(hex(DIVIDER))
                            .bg(hex(FRONT_BG))
                            .child(icon(FOLDER).size(px(13.0)).text_color(hex(MUTED)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                    .text_size(px(12.0))
                                    .text_color(hex(0xD9D8D6))
                                    .child(saved),
                            ),
                    )
                    .child(div().text_size(px(12.0)).text_color(hex(DIM)).child(note)),
            )
            .children(error.map(|error| {
                div()
                    .mx(px(24.0))
                    .mt_3()
                    .text_size(px(13.0))
                    .text_color(hex(DANGER))
                    .child(error)
            }))
            .child(
                div()
                    .mt(px(18.0))
                    .px(px(24.0))
                    .py(px(14.0))
                    .border_t_1()
                    .border_color(hex(DIVIDER))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(hex(MUTED))
                            .child(summary),
                    )
                    .child(probed(
                        "skill-add-cancel",
                        ghost("skill-add-cancel", "Cancel", !busy).when(!busy, |this| {
                            this.on_click(cx.listener(|this, _, _, cx| {
                                this.skl.add = None;
                                cx.notify();
                            }))
                        }),
                    ))
                    .child(probed(
                        "skill-add-submit",
                        pill("skill-add-submit", if busy { "Adding…" } else { "Add skill" }, ready).when(
                            ready,
                            |this| this.on_click(cx.listener(|this, _, _, cx| this.submit_add_skill(cx))),
                        ),
                    )),
            );
        let _ = theme;
        Modal::new("skill-add", true)
            .placement(ModalPlacement::Top)
            .scrim_color(gpui::rgba(0x0505_069e).into())
            .initial_focus(form.query.focus_handle(cx))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open && !this.skl.add.as_ref().is_some_and(|form| form.busy) {
                    this.skl.add = None;
                    cx.notify();
                }
            }))
            .panel(panel)
            .into_any_element()
    }

    /// The skills.sh tab: a search box (Enter, or a pause in typing, searches) and the results
    /// as a list to pick one from.
    fn skills_sh_tab(
        &self,
        company: &CompanyView,
        form: &AddForm,
        field: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = if form.searching {
            "Searching…".to_string()
        } else {
            match &form.results {
                Some(results) => plural(results.len(), "result", "results"),
                None => "↵ to search".to_string(),
            }
        };
        let search = probed(
            "skill-add-search",
            field
                .child(icon(SEARCH).size(px(14.0)).text_color(hex(DIM)))
                .child(div().flex_1().min_w_0().child(form.query.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.0))
                        .text_color(hex(DIM))
                        .child(count),
                ),
        );
        let Some(results) = &form.results else {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(search)
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(hex(DIM))
                        .child("Search the skills.sh directory, then pick one."),
                )
                .into_any_element();
        };
        let rows: Vec<AnyElement> = results
            .iter()
            .enumerate()
            .map(|(ix, found)| {
                let added = company.library.iter().any(|skill| skill.name == found.name);
                let on = form.pick == Some(ix);
                let radio = div()
                    .mt(px(2.0))
                    .size(px(16.0))
                    .flex_none()
                    .rounded_full()
                    .when(on, |this| this.border(px(5.0)).border_color(brand::done()))
                    .when(!on, |this| {
                        this.border(px(1.5))
                            .border_color(hex(RADIO_OFF))
                            .when(added, |this| this.border_dashed())
                    });
                let row = div()
                    .id(("skill-found", ix))
                    .flex()
                    .items_start()
                    .gap_3()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .when(on, |this| this.bg(hex(0x1F1F22)).border_1().border_color(hex(0x4A4A4E)))
                    .when(added, |this| this.opacity(0.55))
                    .when(!added, |this| {
                        this.cursor_pointer()
                            .when(!on, |this| this.hover(|style| style.bg(hex(ROW_HOVER))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(form) = this.skl.add.as_mut() {
                                    form.pick = Some(ix);
                                    form.error = None;
                                }
                                cx.notify();
                            }))
                    })
                    .child(radio)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(hex(FG))
                                            .child(found.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                            .text_size(px(12.0))
                                            .text_color(hex(DIM))
                                            .child(found.key()),
                                    ),
                            )
                            .children(found_description(found).map(|text| {
                                div()
                                    .mt_0p5()
                                    .text_size(px(12.5))
                                    .text_color(hex(MUTED))
                                    .child(text)
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(hex(DIM))
                            .child(if added {
                                "Already added".to_string()
                            } else {
                                format!("{} installs", found.installs)
                            }),
                    );
                probed_wide(format!("skill-found-{ix}"), row)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(search)
            .child(
                div()
                    .id("skill-found-list")
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .max_h(px(300.0))
                    .overflow_y_scroll()
                    .mx(px(-10.0))
                    .when(results.is_empty(), |this| {
                        this.child(
                            div()
                                .px(px(12.0))
                                .py_2()
                                .text_size(px(13.0))
                                .text_color(hex(MUTED))
                                .child("Nothing on skills.sh matches."),
                        )
                    })
                    .children(rows),
            )
            .into_any_element()
    }

    /// Review changes / See the diff: what each update changes, as a diff.
    pub(in crate::shell) fn skill_diff_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(folders) = self.skl.diff.as_ref() else {
            return Dialog::new("skill-diff", false).into_any_element();
        };
        let Some(company) = self.current_company() else {
            return div().into_any_element();
        };
        let skills: Vec<(&LibrarySkill, &Update)> = folders
            .iter()
            .filter_map(|folder| {
                let skill = listed(company).find(|skill| &skill.folder == folder)?;
                Some((skill, self.skill_update(skill)?))
            })
            .collect();
        let sections = skills.iter().map(|(skill, update)| {
            let lines = update.diff.lines().take(4000).map(|line| {
                div()
                    .min_h(px(17.0))
                    .text_color(hex(diff_line_color(line)))
                    .child(line.to_string())
            });
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hex(FG))
                                .child(skill.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(hex(MUTED))
                                .child(update_short(update)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .p_3()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(hex(DIVIDER))
                        .bg(hex(FRONT_BG))
                        .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                        .text_size(px(12.0))
                        .when(update.diff.is_empty(), |this| {
                            this.text_color(hex(MUTED)).child("No diff to show.")
                        })
                        .children(lines),
                )
        });
        let title = match skills.as_slice() {
            [(skill, _)] => format!("What updating {} changes", skill.name),
            _ => "What the updates change".to_string(),
        };
        Dialog::new("skill-diff", true)
            .width(px(860.0))
            .title(title)
            .description("Installed files on the − side, the newer ones on the + side.")
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.skl.diff = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("skill-diff-scroll")
                    .max_h(px(560.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(sections),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_skill_md_front_matter() {
        assert_eq!(
            split_front_matter("---\nname: a\nversion: 1\n---\n# A\nbody"),
            (Some("name: a\nversion: 1"), "# A\nbody")
        );
        assert_eq!(
            split_front_matter("# No front matter"),
            (None, "# No front matter")
        );
        assert_eq!(split_front_matter("---\nunclosed"), (None, "---\nunclosed"));
    }

    #[test]
    fn names_a_skill_from_its_url_or_folder() {
        assert_eq!(
            name_from("https://github.com/kitsune/release-checklist.git"),
            "release-checklist"
        );
        assert_eq!(name_from("git@github.com:kitsune/caption-qa"), "caption-qa");
        assert_eq!(name_from("/Users/ren/skills/outline/"), "outline");
    }

    #[test]
    fn filters_by_source() {
        let git = Source::Git { url: None };
        assert!(SourceFilter::Git.admits(&git) && SourceFilter::All.admits(&git));
        assert!(!SourceFilter::Local.admits(&git) && !SourceFilter::SkillsSh.admits(&git));
        assert!(SourceFilter::Local.admits(&Source::Local));
    }

    #[test]
    fn says_what_an_update_brings() {
        let newer = |behind, version: Option<&str>| Update {
            behind,
            version: version.map(String::from),
            ..Default::default()
        };
        assert_eq!(update_short(&newer(None, Some("1.5.0"))), "1.5.0 available");
        assert_eq!(update_short(&newer(Some(1), None)), "1 commit behind");
        assert_eq!(update_short(&newer(None, None)), "update available");
        assert_eq!(
            update_sentence("release-checklist", &newer(Some(2), Some("1.2.0"))),
            "release-checklist is 2 commits behind its repository (1.2.0)."
        );
        assert_eq!(
            update_sentence("youtube-upload", &newer(None, Some("1.5.0"))),
            "youtube-upload 1.5.0 is available."
        );
    }

    #[test]
    fn stacks_four_faces_then_a_count() {
        assert_eq!(stack_split(0), (0, 0));
        assert_eq!(stack_split(4), (4, 0));
        assert_eq!(stack_split(6), (4, 2));
    }

    #[test]
    fn says_who_gets_a_new_skill() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(names_list(&names(&["Fern", "Scout", "Bram"])), "Fern, Scout and Bram");
        assert_eq!(
            saved_note(&names(&["Bram"]), true),
            "Bram gets it from this folder, so a later update reaches it."
        );
        assert_eq!(
            saved_note(&names(&["Bram", "Ivy"]), true),
            "Bram and Ivy get it from this folder, so a later update reaches both."
        );
        assert_eq!(
            saved_note(&names(&["Bram", "Ivy", "Pip"]), true),
            "Bram, Ivy and Pip get it from this folder, so a later update reaches all of them."
        );
        assert!(saved_note(&names(&["Bram"]), false).contains("It is a copy"));
        assert!(saved_note(&[], true).starts_with("No bot gets it yet."));
    }

    #[test]
    fn shortens_an_install_date() {
        assert_eq!(short_date("2026-12-02T10:00:00Z").as_deref(), Some("Dec 2"));
        assert_eq!(short_date("2026-01-31").as_deref(), Some("Jan 31"));
        assert_eq!(short_date("2026-13-02"), None);
        assert_eq!(short_date("yesterday"), None);
    }

    #[test]
    fn describes_only_loomfox_preset_results() {
        let preset = &loomfox_core::bots::presets()[0];
        let found = |source: &str, name: &str| Found {
            source: source.into(),
            name: name.into(),
            installs: "1K".into(),
        };
        assert_eq!(
            found_description(&found("loomfoxAI/bots", &preset.name.to_uppercase())),
            Some(preset.description.as_str())
        );
        assert_eq!(found_description(&found("someone/else", &preset.name)), None);
        assert_eq!(found_description(&found("loomfoxai/bots", "not-a-preset")), None);
    }

    #[test]
    fn names_the_changed_files() {
        let files = |n: usize| (0..n).map(|ix| format!("f{ix}")).collect::<Vec<_>>();
        assert_eq!(changes_sentence(&[]), None);
        assert_eq!(
            changes_sentence(&["SKILL.md".into(), "scripts/chapters.py".into()]).as_deref(),
            Some("Changes SKILL.md and scripts/chapters.py.")
        );
        assert_eq!(
            changes_sentence(&files(5)).as_deref(),
            Some("Changes f0, f1, f2 and 2 other files.")
        );
    }

    #[test]
    fn searches_names_and_descriptions_ignoring_case() {
        let skill = LibrarySkill {
            name: "youtube-upload".into(),
            description: Some("Uploads a finished cut".into()),
            version: None,
            level: Some(Level::Company),
            entry: PathBuf::new(),
            folder: PathBuf::new(),
            skill_md: PathBuf::new(),
            linked: false,
            source: Source::Local,
            copy_of: None,
            checkout: None,
            root: None,
            commit: None,
            edited: None,
        };
        assert!(matches_query(&skill, ""));
        assert!(matches_query(&skill, " YouTube "));
        assert!(matches_query(&skill, "finished CUT"));
        assert!(!matches_query(&skill, "caption"));
    }

    fn skill(name: &str, level: Option<Level>, source: Source) -> LibrarySkill {
        LibrarySkill {
            name: name.into(),
            description: None,
            version: None,
            level,
            entry: PathBuf::new(),
            folder: PathBuf::new(),
            skill_md: PathBuf::new(),
            linked: false,
            source,
            copy_of: None,
            checkout: None,
            root: None,
            commit: None,
            edited: None,
        }
    }

    fn skills_sh() -> Source {
        Source::SkillsSh {
            source: "anthropics/skills".into(),
            url: String::new(),
            skill_path: String::new(),
            commit: String::new(),
            installed_at: String::new(),
        }
    }

    #[test]
    fn source_counts_follow_the_level() {
        let skills = [
            skill("frontend-design", Some(Level::Company), skills_sh()),
            skill("autoplan", Some(Level::Company), Source::Local),
            skill("pdf", None, skills_sh()),
            skill("docx", None, skills_sh()),
            skill("notes", None, Source::Local),
        ];
        let skills: Vec<&LibrarySkill> = skills.iter().collect();
        // All, skills.sh, GitHub, Local.
        assert_eq!(source_counts(&skills, LevelFilter::All), [5, 3, 0, 2]);
        assert_eq!(source_counts(&skills, LevelFilter::Company), [2, 1, 0, 1]);
        assert_eq!(source_counts(&skills, LevelFilter::Globe), [0, 0, 0, 0]);
        assert_eq!(source_counts(&skills, LevelFilter::Library), [3, 2, 0, 1]);
        assert!(LevelFilter::Library.admits(None) && !LevelFilter::Globe.admits(None));
    }

    #[test]
    fn says_what_is_empty_and_offers_a_way_out() {
        use EmptyAction::*;
        // The user's case: nothing on the globe, plenty in the library.
        let (line, actions) =
            empty_state("test_company", 152, 0, LevelFilter::Globe, SourceFilter::All, "", 130);
        assert!(line.starts_with("Your globe has no skills yet."), "{line}");
        assert_eq!(actions, [ShowLibrary, AddSkill]);
        let (line, actions) =
            empty_state("test_company", 152, 22, LevelFilter::Company, SourceFilter::Git, "", 130);
        assert_eq!(line, "No GitHub skills in test_company.");
        assert_eq!(actions, [ShowAllSources, AddSkill]);
        let (line, actions) = empty_state("test_company", 152, 22, LevelFilter::All, SourceFilter::All, "pdf", 0);
        assert_eq!(line, "No skill matches “pdf”.");
        assert_eq!(actions, [ClearSearch]);
        assert_eq!(empty_state("c", 0, 0, LevelFilter::All, SourceFilter::All, "", 0).1, [AddSkill]);
        assert!(!line.contains('/'), "no paths in the copy");
    }

    #[test]
    fn the_subtitle_counts_the_library() {
        assert_eq!(
            subtitle("test_company", 22, 0, 130),
            "What your bots know how to do. 22 from test_company, 0 from your globe. 130 more are on this computer that no bot has yet."
        );
        assert_eq!(subtitle("c", 1, 2, 0), "What your bots know how to do. 1 from c, 2 from your globe.");
    }

    #[test]
    fn a_copy_shows_its_source_and_whether_it_changed() {
        let mut copy = skill("frontend-design", Some(Level::Company), skills_sh());
        assert_eq!(source_detail(&copy), "anthropics/skills@frontend-design");
        copy.copy_of = Some(PathBuf::from("/home/ren/.agents/skills/frontend-design"));
        assert_eq!(source_detail(&copy), "anthropics/skills@frontend-design · copy");
        assert_eq!(source_detail(&skill("notes", None, Source::Local)), "on this computer");
        let claude = skill("notes", None, Source::Agent { agent: "Claude Code" });
        assert_eq!((claude.source.label(), source_detail(&claude).as_str()), ("Claude Code", "its skills folder"));
        assert!(SourceFilter::Local.admits(&claude.source) && !updatable(&claude));
    }
}
