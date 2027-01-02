//! Code mode's left panel: "Projects" (its view menu), the bell and Add project, the company's
//! row, its project groups, each project with its sessions' state counts, and an open project's
//! sessions: you on main, then one row per open session (each agent's and each terminal's tab,
//! whoever runs it and in whichever folder), "New worktree" last. Tasks are Companies mode's:
//! nothing here reads or shows one. The bell swaps the list for Activity (see `activity.rs`).

use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, Context, Div, FontWeight, Hsla, SharedString, Window, div, prelude::*, px, rgb};
use loomfox_agents::SessionStatus;
use loomfox_agents::jobs::{Subagent, SubagentState};
use loomfox_core::task_state::TaskState;

use crate::data::{CompanyView, WorktreeRow};
use crate::panes::PaneId;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::atoms::logos::agent_mark;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::molecules::project_tile::project_tile;
use crate::shell::organisms::terminal_view::Launch;
use crate::shell::pages::onboarding::probed;
use crate::shell::{SIDEBAR, Shell};
use crate::tokens::brand;
use crate::tokens::icons::{
    BELL, CHEVRON_DOWN, CHEVRON_RIGHT, CHEVRONS_UP_DOWN, ELLIPSIS, EYE, EYE_OFF, FOLDER_OPEN,
    DOWNLOAD, FOLDER_PLUS, GITHUB, IMAGE, LAYERS, PENCIL, PLUS, SETTINGS, TRASH_2, ARROW_RIGHT, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem, Submenu};
use crate::ui::popover::{Align, Side};
use crate::ui::scroll_area::ScrollArea;

/// The narrowest a name (a bot's, a project's, a task's) gets: about six letters, never "…".
const NAME_MIN: f32 = 60.0;
/// Six letters or fewer: always shown whole.
fn short_name(name: &str) -> bool {
    name.chars().count() <= 6
}

/// How much faster than a name a role shrinks: it gives way first.
const GIVES_WAY: f32 = 1000.0;

/// The panel's quiet greys and fills, after the Code boards.
fn line() -> Hsla {
    rgb(0x232326).into()
}
fn hover_bg() -> Hsla {
    rgb(0x141416).into()
}
fn selected_bg() -> Hsla {
    rgb(0x1a1a1d).into()
}
fn chevron() -> Hsla {
    rgb(0x6e6d72).into()
}
fn count_grey() -> Hsla {
    rgb(0x8e8d91).into()
}
fn chip_bg() -> Hsla {
    rgb(0x1d1d20).into()
}
/// An open session (a terminal tab: an agent's or a plain shell's), as its row shows it.
pub(in crate::shell) struct SessionRow {
    /// The folder it runs in: its tab set's.
    pub path: PathBuf,
    pub pane: PaneId,
    pub ix: usize,
    /// The bot running it; None for you.
    pub fox: Option<String>,
    /// The agent's catalog id and name; None for a terminal.
    pub agent: Option<(String, String)>,
    /// Its own state: shape and words ("Needs you: Allow Bash?", "Failed: exit 2").
    pub glyph: Glyph,
    pub words: String,
    /// When its tab opened: rows keep that order.
    pub opened: u64,
    /// The subagents it started, from its transcript (Claude Code only).
    pub subagents: Vec<Subagent>,
}

/// What an open session says of itself, on its row and its tab: how its program ended once it
/// has (with its tab still open), its bot paused, else its own state from its session file (an
/// agent's, [`loomfox_core::task_state::for_session`]), else what its program reports. Never its
/// task's status.
pub(in crate::shell) fn session_face(
    state: Option<&TaskState>,
    status: SessionStatus,
    exit: Option<Option<i32>>,
    failed_code: Option<i32>,
    question: Option<&str>,
    paused: bool,
    now: u64,
) -> (Glyph, String) {
    match exit {
        Some(Some(0)) => return (Glyph::Done, Glyph::Done.label().into()),
        Some(Some(code)) => return (Glyph::Failed, t!("session.face.failed_exit", code = code).into()),
        Some(None) => return (Glyph::Interrupted, Glyph::Interrupted.label().into()),
        None => {},
    }
    if paused {
        return (Glyph::Paused, Glyph::Paused.label().into());
    }
    // A session at its prompt is just idle (a bot's "Idle · no task" is about the bot).
    if let Some(TaskState::Idle) = state {
        return (Glyph::Idle, Glyph::Idle.label().into());
    }
    if let Some(state) = state {
        return (Glyph::of(state), crate::i18n::state_line(state, now));
    }
    match status {
        SessionStatus::Working => (Glyph::Working, Glyph::Working.label().into()),
        SessionStatus::NeedsYou => match question.filter(|question| !question.is_empty()) {
            Some(question) => (Glyph::NeedsYou, crate::i18n::needs_you(question)),
            None => (Glyph::NeedsYou, Glyph::NeedsYou.label().into()),
        },
        SessionStatus::Failed => match failed_code {
            Some(code) => (Glyph::Failed, t!("session.face.failed_exit", code = code).into()),
            None => (Glyph::Failed, Glyph::Failed.label().into()),
        },
        SessionStatus::Ready => (Glyph::Done, Glyph::Done.label().into()),
        SessionStatus::Idle => (Glyph::Idle, Glyph::Idle.label().into()),
    }
}

/// The tabs of `layout` that are sessions (`is_session`), pane by pane in reading order.
pub(in crate::shell) fn sessions_in<T>(layout: &crate::panes::Layout<T>, is_session: impl Fn(&T) -> bool) -> Vec<(PaneId, usize)> {
    let mut out = Vec::new();
    for pane in layout.order() {
        let Some(tabs) = layout.pane(pane) else { continue };
        out.extend(tabs.tabs.iter().enumerate().filter(|(_, tab)| is_session(tab)).map(|(ix, _)| (pane, ix)));
    }
    out
}

/// What an open project lists, in order: you on main (when it has a checkout) with the sessions
/// running there nested under it, then the sessions in folders with no row of their own, then
/// New worktree (for a git project).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum NestItem {
    /// You on main, and the sessions (by index) that run in it.
    You(Vec<usize>),
    Session(usize),
    NewWorktree,
}

/// [`NestItem`]s for a project whose main checkout is `main` (if any), with sessions running in
/// `sessions` (each one's folder, in row order).
pub(in crate::shell) fn nest_items(main: Option<&Path>, sessions: &[&Path], git: bool) -> Vec<NestItem> {
    let inside = |path: &Path| main.is_some_and(|main| main == path);
    let mut out: Vec<NestItem> = main
        .map(|_| NestItem::You(sessions.iter().enumerate().filter(|(_, path)| inside(path)).map(|(n, _)| n).collect()))
        .into_iter()
        .collect();
    out.extend(sessions.iter().enumerate().filter(|(_, path)| !inside(path)).map(|(n, _)| NestItem::Session(n)));
    out.extend(git.then_some(NestItem::NewWorktree));
    out
}

/// The line rows nested one level down hang from: a session's under its folder, a subagent's
/// under its session.
fn nest_group(children: Vec<AnyElement>) -> Div {
    div().min_w_0().flex().flex_col().gap(px(2.0)).ml(px(9.0)).pl(px(9.0)).border_l_1().border_color(line()).children(children)
}

/// The finished subagents a session's row keeps under it, newest last; running ones all show.
const SUBAGENTS_DONE_SHOWN: usize = 3;

/// The subagents a session's row shows: every running one, and the last few finished.
pub(in crate::shell) fn shown_subagents(agents: &[Subagent]) -> Vec<&Subagent> {
    let finished = agents.iter().filter(|agent| agent.state != SubagentState::Running).count();
    let mut skip = finished.saturating_sub(SUBAGENTS_DONE_SHOWN);
    agents
        .iter()
        .filter(|agent| {
            if agent.state == SubagentState::Running || skip == 0 {
                return true;
            }
            skip -= 1;
            false
        })
        .collect()
}

/// Where a session runs, as its row says it quietly: the folder's branch, else its name.
pub(in crate::shell) fn session_place(path: &Path, branch: Option<&str>) -> String {
    branch
        .map(str::to_string)
        .or_else(|| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// Whether folder `path` belongs to a project at `project` (its folder) with checkout `repo`:
/// the checkout itself, or anything under the project's folder (its worktrees).
pub(in crate::shell) fn in_project(path: &Path, project: &Path, repo: Option<&Path>) -> bool {
    repo.is_some_and(|repo| path.starts_with(repo)) || path.starts_with(project)
}

/// The order state counts read in: what needs you first, what is quiet last.
pub(in crate::shell) fn roll_rank(glyph: Glyph) -> u8 {
    match glyph {
        Glyph::NeedsYou | Glyph::Stopped | Glyph::Interrupted => 0,
        Glyph::Failed => 1,
        Glyph::Working | Glyph::Monitoring => 2,
        Glyph::Review => 3,
        Glyph::Done => 4,
        _ => 5,
    }
}

/// Counts of each shape in `glyphs`, in [`roll_rank`] order.
pub(in crate::shell) fn roll_up(glyphs: impl IntoIterator<Item = Glyph>) -> Vec<(Glyph, usize)> {
    let mut out: Vec<(Glyph, usize)> = Vec::new();
    for glyph in glyphs {
        match out.iter_mut().find(|(seen, _)| *seen == glyph) {
            Some((_, n)) => *n += 1,
            None => out.push((glyph, 1)),
        }
    }
    out.sort_by_key(|(glyph, _)| roll_rank(*glyph));
    out
}

/// "1 project", "8 projects".
pub(in crate::shell) fn project_count(n: usize) -> String {
    if n == 1 { t!("sidebar.project_count_one").into() } else { t!("sidebar.project_count_other", count = n).into() }
}

/// A hover-only square button for a row (its "⋯" or "+").
fn row_button(id: impl Into<gpui::ElementId>, glyph: &'static [u8], group: &str, on: bool) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .w(px(22.0))
        .h(px(20.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .when(on, |this| this.bg(rgb(0x242427)))
        .when(!on, |this| this.invisible().group_hover(SharedString::from(group.to_string()), |s| s.visible()))
        .hover(|style| style.bg(rgb(0x242427)))
        .child(icon(glyph).size(px(13.0)).text_color(rgb(0xaaa9ad)))
}

/// The header's square icon buttons (the bell, Add project).
pub(in crate::shell) fn head_button(id: &'static str, on: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .size(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .when(on, |this| this.bg(brand::fox_orange()))
        .when(!on, |this| this.hover(|style| style.bg(chip_bg())))
}

/// [`probed`] for a row that fills the panel's width.
fn row_probe(name: impl Into<String>, element: impl IntoElement) -> AnyElement {
    let name = name.into();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .on_children_prepainted(move |bounds, _, _| {
            if let Some(bounds) = bounds.first() {
                crate::probe::record(name.clone(), *bounds);
            }
        })
        .child(element)
        .into_any_element()
}

/// Where a clone is, from one of git's progress lines.
#[derive(Debug, PartialEq)]
pub(in crate::shell) struct CloneProgress {
    /// "Receiving objects", in git's words.
    pub phase: String,
    pub percent: Option<u8>,
    /// How many objects (or files) the phase has.
    pub total: Option<u64>,
}

/// Reads `Receiving objects:  45% (578/1284), 1.2 MiB | 2 MiB/s`; None for lines without a phase.
pub(in crate::shell) fn clone_progress(line: &str) -> Option<CloneProgress> {
    let line = line.trim().trim_start_matches("remote:").trim();
    let (phase, rest) = line.split_once(':')?;
    let phase = phase.trim();
    if phase.is_empty() {
        return None;
    }
    let percent = rest.split_once('%').and_then(|(before, _)| before.trim().rsplit(' ').next()?.parse::<u8>().ok()).map(|p| p.min(100));
    let total = rest
        .split_once('(')
        .and_then(|(_, after)| after.split_once(')'))
        .and_then(|(inside, _)| inside.split_once('/'))
        .and_then(|(_, total)| total.trim().parse().ok());
    Some(CloneProgress { phase: phase.to_string(), percent, total })
}

/// 1284 → "1,284".
fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Two paths to one session file: its name is its unique id, so a root reached through a
/// symlink still matches.
fn same_session(a: &Path, b: &Path) -> bool {
    a == b || (a.file_name().is_some() && a.file_name() == b.file_name())
}

impl Shell {
    /// A terminal tab's own state ([`session_face`]): an agent's from its session file, as is a
    /// shell's once an agent typed into it has spoken (its hooks, through the tab's wrapper);
    /// else a terminal's from its program. Paused while its bot is.
    pub(in crate::shell) fn terminal_face(
        &self,
        company: &CompanyView,
        fox: Option<&str>,
        view: &crate::shell::organisms::terminal_view::TerminalView,
        now: u64,
    ) -> (Glyph, String) {
        let agent = matches!(view.launch(), Launch::Agent(_));
        let state = view
            .session_path()
            .and_then(|file| company.home.sessions.iter().find(|open| same_session(&open.session.file, file)))
            .filter(|open| (agent || open.session.status.is_some()) && !view.is_waiting())
            .map(|open| &open.state);
        let paused = fox
            .and_then(|fox| company.profile(fox))
            .is_some_and(|fox| fox.paused_reason.is_some() || crate::shell::templates::companies::over_budget(fox));
        // Ended because its folder went (its task merged): as its session file says, the same as
        // after a restart, whatever its bot does now.
        if let Some(state) = state.filter(|_| view.folder_gone() && view.exit().is_some()) {
            return session_face(Some(state), view.status(), None, None, None, false, now);
        }
        session_face(state, view.status(), view.exit(), view.failed_exit_code(), view.status_detail(), paused, now)
    }

    /// Project `ix`'s open sessions: every terminal tab in a folder of the project, in the order
    /// they opened, each with who runs it and its own state.
    pub(in crate::shell) fn session_rows(&self, ix: usize, cx: &App) -> Vec<SessionRow> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let Some(project) = company.projects.get(ix) else { return Vec::new() };
        let now = loomfox_core::time::now_secs();
        let mut out = Vec::new();
        for (path, layout) in &self.tab_sets {
            if !in_project(path, &project.path, project.repo.as_deref()) {
                continue;
            }
            for (pane, ix) in sessions_in(layout, |tab| tab.terminal().is_some()) {
                let tab = &layout.panes[&pane].tabs[ix];
                let Some(view) = tab.terminal() else { continue };
                let view = view.read(cx);
                let agent = match view.launch() {
                    Launch::Agent(spec) => Some((spec.id.clone(), spec.name.clone())),
                    Launch::Shell => view.front_agent().map(|spec| (spec.id.clone(), spec.name.clone())),
                };
                let (glyph, words) = self.terminal_face(company, tab.fox.as_deref(), view, now);
                // Its subagents come from its transcript, read off the UI thread.
                let subagents = match view.session_path() {
                    Some(session) => {
                        self.tasks.jobs_wanted.borrow_mut().insert(session.to_path_buf(), true);
                        self.tasks.jobs.borrow().get(session).map(|seen| seen.agents.clone()).unwrap_or_default()
                    },
                    None => Vec::new(),
                };
                out.push(SessionRow { path: path.clone(), pane, ix, fox: tab.fox.clone(), agent, glyph, words, opened: view.opened(), subagents });
            }
        }
        out.sort_by(|a, b| (a.opened, &a.path, a.pane, a.ix).cmp(&(b.opened, &b.path, b.pane, b.ix)));
        out
    }

    /// Whether project `ix` shows its worktrees: opened by hand, or holding the selected
    /// worktree unless folded by hand.
    pub(in crate::shell) fn left_project_open(&self, ix: usize) -> bool {
        let Some(company) = self.current_company() else { return false };
        let Some(project) = company.projects.get(ix) else { return false };
        let ui = self.company_ui();
        if ui.open_projects.contains(&project.id) {
            return true;
        }
        let holds_selected =
            self.selected.as_ref().is_some_and(|path| in_project(path, &project.path, project.repo.as_deref()));
        holds_selected && !ui.collapsed_projects.contains(&project.id)
    }

    /// Project `ix` was opened by hand: it isn't New any more.
    fn seen_left_project(&mut self, ix: usize) {
        if let Some(id) = self.current_company().and_then(|company| company.projects.get(ix)).map(|project| project.id.clone()) {
            self.seen_new_project(&id);
        }
    }

    fn toggle_left_project(&mut self, ix: usize, cx: &mut Context<Self>) {
        let open = self.left_project_open(ix);
        let Some(id) = self.current_company().and_then(|company| company.projects.get(ix)).map(|p| p.id.clone()) else { return };
        self.update_company_ui(
            move |ui| {
                if open {
                    ui.open_projects.remove(&id);
                    ui.collapsed_projects.insert(id);
                } else {
                    ui.collapsed_projects.remove(&id);
                    ui.open_projects.insert(id);
                }
            },
            cx,
        );
    }

    /// Folds every project (in group `group`, or all).
    pub(in crate::shell) fn collapse_left_projects(&mut self, group: Option<usize>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let ui = self.company_ui();
        let ids: Vec<String> = company
            .projects
            .iter()
            .map(|project| project.id.clone())
            .filter(|id| group.is_none_or(|group| ui.groups.get(group).is_some_and(|g| g.projects.contains(id))))
            .collect();
        self.update_company_ui(
            move |ui| {
                for id in ids {
                    ui.open_projects.remove(&id);
                    ui.collapsed_projects.insert(id);
                }
            },
            cx,
        );
    }

    /// The projects in the list, in order: not hidden (unless View › Show hidden projects).
    pub(in crate::shell) fn left_listed(&self) -> Vec<usize> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let ui = self.company_ui();
        crate::shell::organisms::projects::ordered(&company.projects, company, &ui)
            .into_iter()
            .filter(|ix| ui.show_hidden || !company.projects[*ix].hidden)
            .collect()
    }

    /// The left panel.
    pub(in crate::shell) fn code_left_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let Some(company) = self.current_company() else { return div() };
        let mut list: Vec<AnyElement> = Vec::new();
        if self.activity.showing {
            list.push(self.activity_header(theme, cx));
            list.extend(self.activity_body(theme, cx));
        } else {
            list.push(self.left_header(theme, cx));
            list.push(self.company_row(company));
            if company.projects.is_empty() {
                list.push(
                    div()
                        .px_2()
                        .py_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_color(theme.foreground).child(t!("sidebar.no_projects")))
                        .child(self.first_project_actions("sidebar", cx))
                        .into_any_element(),
                );
            }
            let listed = self.left_listed();
            let ui = self.company_ui();
            // A clone on its way shows where it will land.
            let cloning = self.cloning_row(theme, cx);
            let cloning_group = cloning.as_ref().and(self.projects.add_to_group);
            let mut cloning = cloning;
            // Projects just added (and in no group) come first, right under the company.
            let is_new = |ix: &usize| ui.group_of(&company.projects[*ix].id).is_none() && self.project_is_new(&company.projects[*ix].id);
            for ix in listed.iter().copied().filter(is_new) {
                list.extend(self.left_project(ix, theme, cx));
            }
            for (group_ix, group) in ui.groups.iter().enumerate() {
                let members: Vec<usize> =
                    listed.iter().copied().filter(|ix| group.projects.contains(&company.projects[*ix].id)).collect();
                list.push(self.group_row(group_ix, &group.name, group.collapsed, &members, theme, cx));
                let here = if cloning_group == Some(group_ix) { cloning.take() } else { None };
                if !group.collapsed && members.is_empty() && here.is_none() {
                    list.push(self.empty_group_hint(group_ix, theme, cx));
                }
                if !group.collapsed && (!members.is_empty() || here.is_some()) {
                    let mut rows: Vec<AnyElement> = here.into_iter().collect();
                    rows.extend(members.iter().flat_map(|ix| self.left_project(*ix, theme, cx)));
                    list.push(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .ml(px(9.0))
                            .mb(px(4.0))
                            .pl(px(7.0))
                            .border_l_1()
                            .border_color(line())
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
            for ix in listed.iter().copied().filter(|ix| ui.group_of(&company.projects[*ix].id).is_none() && !is_new(ix)) {
                list.extend(self.left_project(ix, theme, cx));
            }
            list.extend(cloning);
        }
        list.push(div().h(px(8.0)).into_any_element());
        // The dialogs the panel opens (and the others Code mode keeps here).
        list.push(self.profile_dialog(theme, cx));
        list.push(self.skills_sheet_dialog(theme, cx));
        list.push(self.new_worktree_dialog(theme, cx));
        list.push(self.new_project_dialog(theme, cx));
        list.push(self.empty_project_dialog(theme, cx));
        list.push(self.clone_github_dialog(theme, cx));
        list.push(self.merge_dialog(theme, cx));
        list.push(self.discard_dialog(theme, cx));
        list.push(self.rename_tab_dialog(cx));
        list.push(self.answer_dialog(theme, cx));
        list.push(self.set_aside_dialog(cx));
        list.push(self.command_dialog(theme, cx));
        list.push(self.command_confirm_dialog(theme, cx));
        list.push(self.remove_project_dialog(theme, cx));
        list.push(self.import_sheet(theme, cx));
        div()
            .flex_none()
            .w(px(SIDEBAR))
            .h_full()
            .flex()
            .flex_col()
            .relative()
            .bg(brand::panel())
            .border_r_1()
            .border_color(theme.border)
            .child(
                ScrollArea::new("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .scrollbar(false)
                    .child(div().w_full().min_w_0().overflow_hidden().flex().flex_col().gap(px(2.0)).pl(px(14.0)).pr(px(12.0)).pt(px(16.0)).pb_3().children(list)),
            )
            // Over the list, as the board draws it.
            .children(self.new_group_form(theme, cx))
    }

    /// "⌄ Projects" (the view menu), the bell and Add project.
    fn left_header(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = probed(
            "hdr-projects",
            div()
                .id("projects-view")
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl(px(4.0))
                .pr(px(8.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(|style| style.bg(hover_bg()))
                .child(icon(CHEVRON_DOWN).size(px(14.0)).text_color(theme.muted_foreground))
                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(t!("sidebar.projects"))),
        );
        let add = self.add_project_menu(
            probed(
                "hdr-addproject",
                head_button("add-project-button", false).child(icon(FOLDER_PLUS).size(px(16.0)).text_color(theme.muted_foreground)),
            )
            .into_any_element(),
            cx,
        );
        div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(8.0))
            .pr(px(2.0))
            .child(self.view_menu(trigger, cx))
            .child(div().flex().gap(px(2.0)).child(self.notify_bell(theme, cx)).child(add))
            .into_any_element()
    }

    /// The view menu: Collapse all projects, Show hidden projects.
    fn view_menu(&self, trigger: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.company_ui();
        DropdownMenu::new("view-options", self.projects.options_open)
            .side(Side::Bottom)
            .align(Align::Start)
            .width(px(236.0))
            .trigger(trigger)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.projects.options_open = *open;
                cx.notify();
            }))
            .item(MenuItem::new(t!("sidebar.collapse_all_projects")).icon_svg(CHEVRONS_UP_DOWN).on_select(
                cx.listener(|this, _, _, cx| this.collapse_left_projects(None, cx)),
            ))
            .item(MenuItem::new(t!("sidebar.show_hidden_projects")).icon_svg(EYE).checked(ui.show_hidden).on_select(
                cx.listener(|this, _, _, cx| this.update_company_ui(|ui| ui.show_hidden = !ui.show_hidden, cx)),
            ))
            .into_any_element()
    }

    /// The company: its tile, name and how many projects it lists.
    fn company_row(&self, company: &CompanyView) -> AnyElement {
        let shown = company.projects.iter().filter(|project| !project.hidden).count();
        row_probe(
            "left-company",
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(4.0))
                .py(px(6.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(22.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(brand::fox_orange())
                        .text_color(rgb(0x1a1410))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .child(company.initials.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(brand::cream())
                        .child(company.name.clone()),
                )
                .child(div().flex_none().text_xs().text_color(count_grey()).child(project_count(shown))),
        )
        .into_any_element()
    }

    /// The shapes and counts a folded project or group shows.
    fn roll(&self, counts: Vec<(Glyph, usize)>, id: String, theme: &Theme, cx: &App) -> AnyElement {
        div()
            .ml_auto()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .children(counts.into_iter().map(|(glyph, n)| {
                probed(
                    format!("roll-{id}-{}", glyph.name()),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(crate::shell::glyph_mark(glyph, 12.0, format!("roll-{id}-{}", glyph.name()), theme, cx))
                        .child(n.to_string()),
                )
            }))
            .into_any_element()
    }

    fn project_roll(&self, ix: usize, cx: &App) -> Vec<(Glyph, usize)> {
        roll_up(self.session_rows(ix, cx).into_iter().map(|row| row.glyph))
    }

    /// A group's row: its fold, name and count; folded, its projects' state counts; on hover
    /// its "⋯" (Rename, Add a project, Collapse all, Ungroup).
    fn group_row(
        &self,
        group: usize,
        name: &str,
        collapsed: bool,
        members: &[usize],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = format!("left-group-{group}");
        let menu_open = self.projects.group_menu == Some(group);
        let editing = self.projects.group_edit == Some(group);
        let roll = if collapsed {
            Some(self.roll(roll_up(members.iter().flat_map(|ix| self.project_roll(*ix, cx)).flat_map(|(g, n)| std::iter::repeat_n(g, n))), format!("group-{group}"), theme, cx))
        } else {
            None
        };
        let chev = div()
            .flex_none()
            .w(px(16.0))
            .flex()
            .justify_center()
            .child(icon(if collapsed { CHEVRON_RIGHT } else { CHEVRON_DOWN }).size(px(14.0)).text_color(chevron()));
        let title: AnyElement = if editing {
            div()
                .flex_1()
                .min_w_0()
                .px_1()
                .rounded(px(4.0))
                .border_1()
                .border_color(brand::fox_orange())
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.finish_group_edit(false, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(self.projects.group_name.clone())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .child(div().child(name.to_string()))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(count_grey()).child(members.len().to_string()))
                .into_any_element()
        };
        row_probe(
            format!("group-{group}"),
            div()
                .id(("left-group", group))
                .group(SharedString::from(hover.clone()))
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl(px(2.0))
                .pr(px(6.0))
                .pt(px(7.0))
                .pb(px(5.0))
                .rounded(px(8.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .cursor_pointer()
                .when(menu_open, |this| this.bg(hover_bg()))
                .hover(|style| style.bg(hover_bg()))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    if this.projects.group_edit == Some(group) {
                        return;
                    }
                    // A double-click renames; its first click already folded, so unfold back.
                    let rename = event.click_count() >= 2;
                    this.update_company_ui(
                        move |ui| {
                            if let Some(group) = ui.groups.get_mut(group) {
                                group.collapsed = !group.collapsed;
                            }
                        },
                        cx,
                    );
                    if rename {
                        this.start_group_edit(group, window, cx);
                    }
                }))
                .child(chev)
                .child(title)
                .child(div().flex_1())
                .children(roll.filter(|_| !menu_open))
                .when(!editing, |this| {
                    this.child(
                        div()
                            .id(("group-menu-wrap", group))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(self.group_menu(group, &hover, menu_open, cx)),
                    )
                }),
        )
        .into_any_element()
    }

    fn group_menu(&self, group: usize, hover: &str, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let trigger = probed(format!("group-menu-{group}"), row_button(("group-menu-trigger", group), ELLIPSIS, hover, open));
        let close = |this: &mut Shell| this.projects.group_menu = None;
        DropdownMenu::new(("group-menu", group), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(188.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.projects.group_menu = open.then_some(group);
                cx.notify();
            }))
            .item(MenuItem::new(t!("common.rename")).icon_svg(PENCIL).on_select(cx.listener(move |this, _, window, cx| {
                close(this);
                this.start_group_edit(group, window, cx);
            })))
            .item(MenuItem::new(t!("sidebar.add_a_project")).icon_svg(PLUS).on_select(cx.listener(move |this, _, window, cx| {
                close(this);
                this.open_empty_project(Some(group), window, cx);
            })))
            .item(MenuItem::new(t!("sidebar.collapse_all")).icon_svg(CHEVRONS_UP_DOWN).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                this.collapse_left_projects(Some(group), cx);
            })))
            .separator()
            .item(MenuItem::new(t!("sidebar.ungroup")).icon_svg(LAYERS).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                this.update_company_ui(move |ui| ui.ungroup(group), cx);
            })))
            .into_any_element()
    }

    /// Project `ix`: its row, and when open its worktrees.
    /// A project dropped on another: the other's group, then its place.
    fn drop_left_project(&mut self, dragged: usize, target: usize, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let (Some(from), Some(to)) = (company.projects.get(dragged), company.projects.get(target)) else { return };
        let (id, ui) = (from.id.clone(), self.company_ui());
        let group = ui.group_of(&to.id);
        if ui.group_of(&id) != group {
            self.update_company_ui(move |ui| ui.move_to_group(&id, group), cx);
        }
        self.drop_project_on(dragged, target, cx);
    }

    /// The project a clone is making: its name, a working glyph, and git's progress under it.
    fn cloning_row(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = &self.tasks.new_project;
        if !form.busy || form.source != crate::shell::organisms::tasks::SourceChoice::Clone {
            return None;
        }
        let name = crate::shell::organisms::tasks::repo_name(&form.url.read(cx).text())?;
        let progress = form.progress.as_deref().and_then(clone_progress);
        let (phase, percent, total) = match &progress {
            Some(progress) => (progress.phase.clone(), progress.percent, progress.total),
            None => (t!("sidebar.starting_clone").to_string(), None, None),
        };
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(2.0))
            .pr(px(6.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(selected_bg())
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.foreground)
            .child(div().flex_none().w(px(16.0)).flex().justify_center().child(icon(CHEVRON_RIGHT).size(px(14.0)).text_color(chevron())))
            .child(crate::shell::molecules::project_tile::tile(&name, None, 22.0))
            .child(div().flex_1().min_w(px(NAME_MIN)).truncate().child(name))
            .child(crate::shell::glyph_mark(Glyph::Working, 12.0, "cloning-row".to_string(), theme, cx));
        let under = div()
            .pl(px(34.0))
            .pr(px(6.0))
            .pb(px(6.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(count_grey())
                    .child(div().min_w_0().truncate().child(phase))
                    .children(match (percent, total) {
                        (Some(percent), _) => Some(format!("{percent}%")),
                        (None, Some(total)) => Some(group_digits(total)),
                        (None, None) => None,
                    }
                    .map(|count| div().flex_none().child(count))),
            )
            .child(
                div()
                    .h(px(2.0))
                    .w_full()
                    .rounded_full()
                    .bg(line())
                    .child(div().h_full().rounded_full().bg(brand::fox_orange()).w(gpui::relative(f32::from(percent.unwrap_or(0)) / 100.0))),
            );
        Some(row_probe("cloning-row".to_string(), div().flex().flex_col().rounded(px(8.0)).bg(selected_bg()).child(row).child(under)).into_any_element())
    }

    fn left_project(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let Some(project) = company.projects.get(ix) else { return Vec::new() };
        let open = self.left_project_open(ix);
        let hover = format!("project-header-{ix}");
        let menu_open = self.projects.menu == Some(ix);
        let code = project.repo.is_some();
        let new = self.project_is_new(&project.id);
        let roll = (!open && !new).then(|| self.roll(self.project_roll(ix, cx), format!("project-{ix}"), theme, cx));
        let new_worktree = div()
            .id(("project-new-worktree", ix))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_new_task(ix, window, cx);
            }))
            .child(probed(format!("hdr-newtask-{ix}"), row_button(("project-plus", ix), PLUS, &hover, false)));
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .when(!menu_open, |this| this.invisible().group_hover(SharedString::from(hover.clone()), |s| s.visible()))
            .child(
                div()
                    .id(("project-menu-wrap", ix))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(self.left_project_menu(ix, &hover, cx)),
            )
            .when(code, |this| this.child(new_worktree));
        let row = row_probe(
            format!("project-{ix}"),
            div()
                .id(("left-project", ix))
                .group(SharedString::from(hover.clone()))
                .relative()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pl(px(2.0))
                .pr(px(6.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .cursor_pointer()
                .when(project.hidden, |this| this.opacity(0.5))
                .when(menu_open, |this| this.bg(hover_bg()))
                .hover(|style| style.bg(hover_bg()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.seen_left_project(ix);
                    this.toggle_left_project(ix, cx)
                }))
                .on_mouse_down(gpui::MouseButton::Right, self.on_project_right_click(ix, cx))
                // Dropped on another project, it takes that place (and joins its group).
                .on_drag(
                    crate::shell::organisms::tasks::DraggedProject { project: ix, name: project.name.clone() },
                    |dragged, _, _, cx| cx.new(|_| dragged.clone()),
                )
                .drag_over::<crate::shell::organisms::tasks::DraggedProject>(|style, _, _, _| style.bg(hover_bg()))
                .on_drop(cx.listener(move |this, dragged: &crate::shell::organisms::tasks::DraggedProject, _, cx| {
                    this.drop_left_project(dragged.project, ix, cx)
                }))
                .child(
                    div()
                        .flex_none()
                        .w(px(16.0))
                        .flex()
                        .justify_center()
                        .child(icon(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }).size(px(14.0)).text_color(chevron())),
                )
                .child(project_tile(project, 22.0))
                .child(div().flex_shrink(1.0).min_w(px(NAME_MIN)).truncate().child(project.name.clone()))
                .child(div().flex_1())
                .when(new, |this| {
                    this.child(probed(
                        format!("project-new-{ix}"),
                        div()
                            .flex_none()
                            .when(!menu_open, |this| this.group_hover(SharedString::from(hover.clone()), |s| s.invisible()))
                            .when(menu_open, |this| this.invisible())
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .bg(brand::success().opacity(0.16))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(brand::success())
                            .child(t!("sidebar.new_chip")),
                    ))
                })
                // The counts give way to the row's buttons on hover.
                .children(roll.map(|roll| {
                    div()
                        .flex_none()
                        .when(!menu_open, |this| this.group_hover(SharedString::from(hover.clone()), |s| s.invisible()))
                        .when(menu_open, |this| this.invisible())
                        .child(roll)
                }))
                .child(div().absolute().right(px(6.0)).top_0().bottom_0().flex().items_center().child(controls)),
        )
        .into_any_element();
        let mut out = vec![row];
        if open {
            out.push(self.project_nest(company, ix, theme, cx));
        }
        out
    }

    /// A project's "⋯": Project settings, Change icon, Move to group ›, Hide from sidebar (or
    /// Show in sidebar), Remove project….
    fn left_project_menu(&self, ix: usize, hover: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.projects.menu == Some(ix);
        let trigger = probed(format!("hdr-projectmenu-{ix}"), row_button(("project-menu-trigger", ix), ELLIPSIS, hover, open));
        let Some(company) = self.current_company() else { return trigger.into_any_element() };
        let Some(project) = company.projects.get(ix) else { return trigger.into_any_element() };
        let id = project.id.clone();
        let hidden = project.hidden;
        let ui = self.company_ui();
        let in_group = ui.group_of(&id);
        let close = |this: &mut Shell| this.projects.menu = None;
        let mut move_to = Submenu::new(t!("sidebar.move_to_group")).icon_svg(ARROW_RIGHT).width(px(188.0));
        for (group_ix, group) in ui.groups.iter().enumerate() {
            let id = id.clone();
            move_to = move_to.item(MenuItem::new(group.name.clone()).checked(in_group == Some(group_ix)).on_select(cx.listener(
                move |this, _, _, cx| {
                    close(this);
                    let id = id.clone();
                    this.update_company_ui(move |ui| ui.move_to_group(&id, Some(group_ix)), cx);
                },
            )));
        }
        move_to = move_to
            .item(MenuItem::new(t!("sidebar.no_group")).checked(in_group.is_none()).on_select(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    close(this);
                    let id = id.clone();
                    this.update_company_ui(move |ui| ui.move_to_group(&id, None), cx);
                }
            })))
            .separator()
            .item(MenuItem::new(t!("sidebar.new_group_dots")).icon_svg(PLUS).on_select(cx.listener({
                let (id, name) = (id.clone(), project.name.clone());
                move |this, _, window, cx| {
                    close(this);
                    let (id, name) = (id.clone(), name.clone());
                    let at = std::rc::Rc::new(std::cell::Cell::new(0));
                    let made = at.clone();
                    this.update_company_ui(move |ui| made.set(ui.new_group_from(&id, &name)), cx);
                    this.start_group_edit(at.get(), window, cx);
                }
            })));
        DropdownMenu::new(("project-menu", ix), open)
            .side(Side::Bottom)
            .align(Align::Start)
            .width(px(212.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.projects.menu = open.then_some(ix);
                cx.notify();
            }))
            .item(MenuItem::new(t!("sidebar.project_settings")).icon_svg(SETTINGS).on_select(cx.listener(move |this, _, window, cx| {
                close(this);
                this.open_project_settings(ix, window, cx);
            })))
            .item(MenuItem::new(t!("sidebar.change_icon")).icon_svg(IMAGE).on_select(cx.listener(move |this, _, window, cx| {
                close(this);
                this.open_project_settings(ix, window, cx);
            })))
            .submenu(move_to)
            .item(MenuItem::new(if hidden { t!("sidebar.show_in_sidebar") } else { t!("sidebar.hide_from_sidebar") }).icon_svg(if hidden { EYE } else { EYE_OFF }).on_select(
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.set_project_hidden(ix, !hidden, cx);
                }),
            ))
            .separator()
            .item(MenuItem::new(t!("sidebar.remove_project")).icon_svg(TRASH_2).destructive(true).on_select(cx.listener(
                move |this, _, window, cx| {
                    close(this);
                    this.open_remove_project(ix, window, cx);
                },
            )))
            .into_any_element()
    }

    /// An open project's sessions, on a line down from its row: you on main with the sessions
    /// running there under it, then the sessions in other folders, then New worktree.
    fn project_nest(&self, company: &CompanyView, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let main = company.rows.iter().find(|row| row.project == ix && row.kind == loomfox_core::WorktreeKind::Main);
        let sessions = self.session_rows(ix, cx);
        let git = company.projects.get(ix).is_some_and(|project| project.repo.is_some());
        let folders: Vec<&Path> = sessions.iter().map(|row| row.path.as_path()).collect();
        let items: Vec<AnyElement> = nest_items(main.map(|row| row.path.as_path()), &folders, git)
            .into_iter()
            .filter_map(|item| match item {
                NestItem::You(inside) => main.map(|row| {
                    let you = self.you_row(ix, row, theme, cx);
                    // Sessions brought from another app wait here until opened.
                    let waiting = company.projects.get(ix).map(|project| self.waiting_sessions(&project.path)).unwrap_or_default();
                    if inside.is_empty() && waiting.is_empty() {
                        return you;
                    }
                    let mut nested: Vec<AnyElement> = inside.into_iter().map(|n| self.session_row(ix, n, &sessions[n], true, theme, cx)).collect();
                    nested.extend(waiting.iter().enumerate().map(|(n, waiting)| self.waiting_row(ix, n, waiting, true, theme, cx)));
                    div().min_w_0().flex().flex_col().gap(px(2.0)).child(you).child(nest_group(nested)).into_any_element()
                }),
                NestItem::Session(n) => Some(self.session_row(ix, n, &sessions[n], false, theme, cx)),
                NestItem::NewWorktree => Some(
                    row_probe(
                        format!("left-new-worktree-{ix}"),
                        div()
                            .id(("left-new-worktree", ix))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .pl(px(10.0))
                            .pr(px(8.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .text_size(px(12.5))
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(|style| style.bg(hover_bg()).text_color(theme.foreground))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_new_task(ix, window, cx)))
                            .child(icon(PLUS).size(px(14.0)).text_color(theme.muted_foreground))
                            .child(t!("sidebar.new_worktree")),
                    )
                    .into_any_element(),
                ),
            })
            .collect();
        nest_group(items).mt(px(2.0)).mb(px(8.0)).into_any_element()
    }

    /// Selects worktree `path`, and its tab `(pane, ix)` when given.
    fn open_left(&mut self, path: PathBuf, tab: Option<(PaneId, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        self.select_worktree(Some(path), window, cx);
        if let Some((pane, ix)) = tab {
            self.activate_in(pane, ix, window, cx);
        }
    }

    /// You on the project's main checkout: "You" and its branch.
    fn you_row(&self, ix: usize, row: &WorktreeRow, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let path = row.path.clone();
        let selected = self.selected.as_ref() == Some(&path);
        // A main checkout on a detached HEAD reads as its commit.
        let detached = self.current_company().and_then(|company| company.projects.get(row.project)?.detached.clone());
        let branch = match detached {
            Some(sha) => t!("sidebar.detached_at", sha = sha).into(),
            None => self.git.get(&path).and_then(|status| status.branch.clone()).unwrap_or_else(|| row.label.clone()),
        };
        row_probe(
            format!("row-you-{ix}"),
            div()
                .id(("left-you", ix))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .text_size(px(13.0))
                .cursor_pointer()
                .when(selected, |this| this.bg(selected_bg()))
                .hover(|style| style.bg(hover_bg()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.seen_left_project(ix);
                    this.open_left(path.clone(), None, window, cx)
                }))
                .child(self.user_avatar(20.0, theme))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(t!("common.you")))
                .child(div().ml_auto().min_w_0().truncate().text_xs().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(branch)),
        )
        .into_any_element()
    }

    /// Who runs a session: its bot's face and name, or yours.
    fn who(&self, company: &CompanyView, fox: Option<&str>, size: f32, theme: &Theme) -> (AnyElement, String) {
        match fox {
            Some(fox) => {
                let profile = company.profile(fox);
                let name = company.fox_name(fox);
                (fox_badge(&name, profile.and_then(|p| p.portrait.as_ref()), size), name)
            },
            None => (self.user_avatar(size, theme), t!("common.you").into()),
        }
    }

    /// An open session's row: who runs it, its agent (or Terminal), its own state and the
    /// folder it runs in; a click brings its tab up. Nested under its folder's row (`nested`) it
    /// drops what that row already says: the folder, and "You" for yours (a bot's keeps its face
    /// and name). Its subagents hang under it, one level down.
    fn session_row(&self, ix: usize, n: usize, row: &SessionRow, nested: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let who = (!nested || row.fox.is_some()).then(|| self.who(company, row.fox.as_deref(), 18.0, theme));
        let (mark, what) = match &row.agent {
            Some((agent, name)) => (agent_mark(agent, name, 13.0).into_any_element(), name.clone()),
            None => (
                icon(crate::tokens::icons::SQUARE_TERMINAL).size(px(13.0)).text_color(theme.muted_foreground).into_any_element(),
                t!("session.terminal").to_string(),
            ),
        };
        let place = (!nested).then(|| session_place(&row.path, self.git.get(&row.path).and_then(|status| status.branch.as_deref())));
        let selected = self.selected.as_ref() == Some(&row.path)
            && self.tab_sets.get(&row.path).is_some_and(|layout| layout.focused == row.pane && layout.focused().active == row.ix);
        let (path, at) = (row.path.clone(), (row.pane, row.ix));
        let id = ix * 1000 + n;
        let glyph = row.glyph;
        let tone = if glyph.quiet() { theme.muted_foreground } else { glyph.color(theme) };
        // The state line starts under the agent's name: past the face, or past the mark alone.
        let indent = if who.is_some() { 25.0 } else { 20.0 };
        let what_tone = if who.is_some() { theme.muted_foreground } else { brand::cream() };
        let row_el = row_probe(
            format!("session-{ix}-{n}-{}", glyph.name()),
            div()
                .id(("left-session", id))
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .when(selected, |this| this.bg(selected_bg()))
                .hover(|style| style.bg(hover_bg()))
                .on_click(cx.listener({
                    let path = path.clone();
                    move |this, _, window, cx| this.open_left(path.clone(), Some(at), window, cx)
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .min_w_0()
                        .when_some(who, |this, (face, name)| {
                            let short = short_name(&name);
                            let name = div()
                                .map(|this| if short { this.flex_none() } else { this.flex_shrink(1.0).min_w(px(NAME_MIN)).truncate() })
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(brand::cream())
                                .child(name);
                            match row.fox.as_deref() {
                                // A bot's face and name open its card beside them; the rest of the row brings its tab up.
                                Some(fox) => {
                                    let who = div().flex().items_center().gap(px(7.0)).min_w_0().child(face).child(name).into_any_element();
                                    let opener = self.bot_card_anchor(
                                        &format!("session-who-{id}"),
                                        path.clone(),
                                        fox,
                                        who,
                                        (crate::ui::popover::Side::Right, crate::ui::popover::Align::Start),
                                        px(6.0),
                                        theme,
                                        cx,
                                    );
                                    this.child(div().map(|this| if short { this.flex_none() } else { this.flex_shrink(1.0).min_w(px(NAME_MIN + 25.0)) }).child(opener))
                                },
                                None => this.child(face).child(name),
                            }
                        })
                        .child(div().flex_none().child(mark))
                        .child(
                            div()
                                .flex_shrink(GIVES_WAY)
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(what_tone)
                                .when(nested && row.fox.is_none(), |this| this.text_size(px(13.0)).font_weight(FontWeight::MEDIUM))
                                .child(what),
                        ),
                )
                .child(
                    div()
                        .pl(px(indent))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .min_w_0()
                        .text_xs()
                        .child(crate::shell::glyph_mark(glyph, 12.0, format!("session-{id}"), theme, cx))
                        .child(div().flex_shrink(1.0).min_w_0().truncate().text_color(tone).child(row.words.clone()))
                        .when_some(place, |this, place| {
                            this.child(div().flex_shrink(GIVES_WAY).min_w_0().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(place))
                        }),
                ),
        );
        let agents = shown_subagents(&row.subagents);
        if agents.is_empty() {
            return row_el;
        }
        let subs = agents.into_iter().enumerate().map(|(k, agent)| self.subagent_row(id, k, agent, path.clone(), at, theme, cx)).collect();
        div().min_w_0().flex().flex_col().gap(px(2.0)).child(row_el).child(nest_group(subs)).into_any_element()
    }

    /// A subagent its session started: its state's glyph and what it is for, read
    /// from the session's transcript. It has no tab of its own: a click brings its session's up.
    #[allow(clippy::too_many_arguments)]
    fn subagent_row(
        &self,
        session: usize,
        k: usize,
        agent: &Subagent,
        path: PathBuf,
        at: (PaneId, usize),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glyph = match agent.state {
            SubagentState::Running => Glyph::Working,
            SubagentState::Done => Glyph::Done,
            SubagentState::Failed => Glyph::Failed,
        };
        let tone = if agent.state == SubagentState::Running { theme.foreground } else { theme.muted_foreground };
        row_probe(
            format!("subagent-{session}-{k}-{}", glyph.name()),
            div()
                .id(SharedString::from(format!("left-subagent-{session}-{k}")))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .text_xs()
                .cursor_pointer()
                .hover(|style| style.bg(hover_bg()))
                .on_click(cx.listener(move |this, _, window, cx| this.open_left(path.clone(), Some(at), window, cx)))
                .child(crate::shell::glyph_mark(glyph, 12.0, format!("subagent-{session}-{k}"), theme, cx))
                .child(div().flex_shrink(1.0).min_w_0().truncate().text_color(tone).child(agent.label.clone())),
        )
    }

    /// The Add project menu: Clone from GitHub, Open a folder, New empty project, New group. In
    /// Companies mode its items add a project without leaving the page: Clone from a git repo,
    /// Open a folder and New empty project.
    pub(in crate::shell) fn add_project_menu(&self, trigger: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        self.add_project_menu_in("add-project", self.projects.add_open, |this, open| this.projects.add_open = open, false, trigger, cx)
    }

    /// The Add project menu under any trigger: `open` and `set_open` are its own; `closes_new_worktree`
    /// closes Create worktree first when it was opened from there.
    pub(in crate::shell) fn add_project_menu_in(
        &self,
        id: &'static str,
        open: bool,
        set_open: fn(&mut Shell, bool),
        closes_new_worktree: bool,
        trigger: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let close = move |this: &mut Shell| {
            set_open(this, false);
            if closes_new_worktree {
                this.tasks.new_task.open = false;
            }
        };
        let menu = DropdownMenu::new(id, open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(240.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                set_open(this, *open);
                cx.notify();
            }));
        if self.mode == crate::shell::COMPANIES_MODE {
            return menu
                .item(MenuItem::new(t!("plus.clone_git_repo")).icon_svg(GITHUB).shortcut("⌘⇧G").on_select(cx.listener(
                    move |this, _, window, cx| {
                        close(this);
                        this.open_clone_sheet(window, cx);
                    },
                )))
                .item(MenuItem::new(t!("plus.open_folder")).icon_svg(FOLDER_OPEN).shortcut("⌘O").on_select(cx.listener(
                    move |this, _, window, cx| {
                        close(this);
                        this.open_folder_here(window, cx);
                    },
                )))
                .item(MenuItem::new(t!("plus.new_empty_project")).icon_svg(FOLDER_PLUS).on_select(cx.listener(
                    move |this, _, window, cx| {
                        close(this);
                        this.open_empty_sheet(window, cx);
                    },
                )))
                .separator()
                .item(MenuItem::new(t!("plus.import_projects")).icon_svg(DOWNLOAD).on_select(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        this.open_import_sheet(cx);
                    },
                )))
                .into_any_element();
        }
        menu.item(MenuItem::new(t!("plus.clone_github")).icon_svg(GITHUB).shortcut("⌘⇧G").on_select(cx.listener(move |this, _, window, cx| {
                close(this);
                this.open_clone_github(None, window, cx);
            })))
            // The folder is added at once, a shell opens in it and a toast offers Undo.
            .item(MenuItem::new(t!("plus.open_folder")).icon_svg(FOLDER_OPEN).shortcut("⌘O").on_select(cx.listener(
                move |this, _, window, cx| {
                    close(this);
                    this.open_folder_here(window, cx);
                },
            )))
            .item(MenuItem::new(t!("plus.new_empty_project")).icon_svg(FOLDER_PLUS).shortcut("⇧⌘N").on_select(cx.listener(
                move |this, _, window, cx| {
                    close(this);
                    this.open_empty_project(None, window, cx);
                },
            )))
            .separator()
            .item(MenuItem::new(t!("plus.import_projects")).icon_svg(DOWNLOAD).on_select(cx.listener(move |this, _, _, cx| {
                close(this);
                this.open_import_sheet(cx);
            })))
            .separator()
            .item(MenuItem::new(t!("sidebar.new_group")).icon_svg(LAYERS).on_select(cx.listener(move |this, _, window, cx| {
                close(this);
                this.open_new_group(window, cx);
            })))
            .into_any_element()
    }

    /// The bell: Activity in this panel, with how many agents need you.
    pub(in crate::shell) fn notify_bell(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.activity.showing;
        let badge = self.activity_badge(cx);
        let count = badge.needs;
        let button = head_button("code-bell", on)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_activity(window, cx)))
            .child(icon(BELL).size(px(16.0)).text_color(if on { brand::ink() } else { theme.muted_foreground }))
            .when(count > 0, |this| {
                this.child(div().absolute().top(px(2.0)).right(px(1.0)).child(probed(
                    "code-bell-dot",
                    div()
                        .min_w(px(15.0))
                        .h(px(15.0))
                        .px(px(4.0))
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if on { brand::cream() } else { brand::fox_orange() })
                        .border_2()
                        .border_color(brand::panel())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(if on { brand::ink() } else { rgb(0x1a1410).into() })
                        .child(count.to_string()),
                )))
            });
        let label = if on { t!("sidebar.back_to_projects") } else { t!("activity.title") };
        let tip = match badge.summary() {
            Some(summary) => format!("{label}\n{summary}"),
            None => label.to_string(),
        };
        crate::ui::tooltip::Tooltip::new("code-bell-tip", tip).trigger(probed("code-bell", button)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_needs_you_first_and_quiet_last() {
        let counts = roll_up([Glyph::Working, Glyph::Idle, Glyph::NeedsYou, Glyph::Working, Glyph::Review]);
        assert_eq!(counts, vec![(Glyph::NeedsYou, 1), (Glyph::Working, 2), (Glyph::Review, 1), (Glyph::Idle, 1)]);
        assert!(roll_up([]).is_empty());
    }

    #[test]
    fn short_names_never_shrink_and_long_ones_keep_six_letters() {
        assert!(short_name("Fern") && short_name("Sorrel"));
        assert!(!short_name("Juniper") && !short_name("Wilhelmina"));
        // Six letters of a semibold 13.5px name, and the ellipsis, fit the floor.
        const { assert!(NAME_MIN >= 6.0 * 7.5) };
    }

    #[test]
    fn git_progress_lines_give_the_phase_percent_and_total() {
        assert_eq!(
            clone_progress("Receiving objects:  45% (578/1284), 1.2 MiB | 2.0 MiB/s"),
            Some(CloneProgress { phase: "Receiving objects".into(), percent: Some(45), total: Some(1284) })
        );
        assert_eq!(
            clone_progress("remote: Counting objects: 100% (12/12), done."),
            Some(CloneProgress { phase: "Counting objects".into(), percent: Some(100), total: Some(12) })
        );
        assert_eq!(clone_progress("Cloning into 'repo'..."), None);
        assert_eq!(group_digits(1284), "1,284");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1_000_000), "1,000,000");
    }

    /// One row per open session: two in one worktree are two rows, closing one leaves one,
    /// closing both leaves none for that worktree while you on main stays. The rows come from
    /// the tabs alone: the worktree's folder, branch and task stay on disk.
    #[test]
    fn each_open_session_is_a_row_and_closing_it_takes_only_its_row() {
        use crate::panes::Layout;
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("projects/booking/work/1-bright-heron");
        std::fs::create_dir_all(&worktree).unwrap();
        let task_file = dir.path().join("projects/booking/tasks/1-bright-heron.md");
        std::fs::create_dir_all(task_file.parent().unwrap()).unwrap();
        std::fs::write(&task_file, "+++\ntitle = \"bright-heron\"\n+++\n").unwrap();
        // (is a session, what) per tab: a Markdown tab is no session.
        let mut layout: Layout<(bool, &str)> = Layout::new();
        layout.focused_mut().push((true, "claude"));
        layout.focused_mut().push((false, "README.md"));
        layout.focused_mut().push((true, "terminal"));
        let rows = |layout: &Layout<(bool, &str)>| sessions_in(layout, |tab| tab.0);
        assert_eq!(rows(&layout), vec![(0, 0), (0, 2)]);
        let main = dir.path().join("projects/booking/repo");
        assert_eq!(
            nest_items(Some(&main), &[worktree.as_path(); 2][..rows(&layout).len()], true),
            vec![NestItem::You(vec![]), NestItem::Session(0), NestItem::Session(1), NestItem::NewWorktree]
        );
        layout.take(0, 2);
        assert_eq!(rows(&layout), vec![(0, 0)]);
        layout.take(0, 0);
        assert!(rows(&layout).is_empty());
        assert_eq!(nest_items(Some(&main), &[], true), vec![NestItem::You(vec![]), NestItem::NewWorktree], "you on main always");
        assert!(worktree.is_dir() && task_file.is_file(), "closing sessions deletes nothing");
        // A worktree is the project's by its folder, the checkout too; another project's isn't.
        let project = dir.path().join("projects/booking");
        assert!(in_project(&worktree, &project, Some(&project.join("repo"))));
        assert!(in_project(&dir.path().join("elsewhere/repo"), &project, Some(&dir.path().join("elsewhere/repo"))));
        assert!(!in_project(&dir.path().join("projects/site/work/2-x"), &project, None));
        assert_eq!(session_place(&worktree, Some("test_fox/bright-heron")), "test_fox/bright-heron");
        assert_eq!(session_place(&worktree, None), "1-bright-heron");
    }

    /// A session whose program died: with its tab open it keeps its row, saying how it ended
    /// (it has left the open sessions, so only the tab speaks), until the tab closes; with no
    /// tab there is no row at all.
    #[test]
    fn a_dead_sessions_row_follows_its_tab() {
        use crate::panes::Layout;
        let mut layout: Layout<(bool, &str)> = Layout::new();
        layout.focused_mut().push((true, "codex"));
        let rows = |layout: &Layout<(bool, &str)>| sessions_in(layout, |tab| tab.0);
        assert_eq!(rows(&layout).len(), 1);
        assert_eq!(session_face(None, SessionStatus::Failed, Some(Some(3)), Some(3), None, false, 0), (Glyph::Failed, "Failed: exit 3".into()));
        assert_eq!(session_face(None, SessionStatus::Failed, Some(None), None, None, false, 0), (Glyph::Interrupted, "Interrupted".into()));
        assert_eq!(session_face(None, SessionStatus::Ready, Some(Some(0)), None, None, false, 0), (Glyph::Done, "Done".into()));
        layout.take(0, 0);
        assert!(rows(&layout).is_empty());
        assert_eq!(nest_items(Some(Path::new("/p/repo")), &[], true), vec![NestItem::You(vec![]), NestItem::NewWorktree]);
    }

    /// Sessions running in the main checkout hang under its row (once each, in row order);
    /// a session in a folder with no row of its own stays a row of its own, keeping its place.
    #[test]
    fn sessions_in_main_nest_under_its_row_and_others_stay_loose() {
        let main = Path::new("/g/projects/forge/repo");
        let work = Path::new("/g/projects/forge/work/2-calm-otter");
        assert_eq!(
            nest_items(Some(main), &[main, work, Path::new("/g/projects/forge/repo/"), work], true),
            vec![NestItem::You(vec![0, 2]), NestItem::Session(1), NestItem::Session(3), NestItem::NewWorktree],
            "a trailing slash is the same folder"
        );
        assert_eq!(nest_items(None, &[main, work], false), vec![NestItem::Session(0), NestItem::Session(1)], "no main row: every session loose");
        assert_eq!(nest_items(Some(main), &[work], false), vec![NestItem::You(vec![]), NestItem::Session(0)]);
    }

    /// A session shows every running subagent and only its last few finished ones, in order.
    #[test]
    fn a_session_keeps_its_running_subagents_and_its_last_finished_ones() {
        let agent = |label: &str, state| Subagent { id: label.into(), label: label.into(), kind: None, state };
        use SubagentState::{Done, Failed, Running};
        let agents = vec![agent("a", Done), agent("b", Running), agent("c", Failed), agent("d", Done), agent("e", Done), agent("f", Running)];
        let shown: Vec<&str> = shown_subagents(&agents).iter().map(|agent| agent.label.as_str()).collect();
        assert_eq!(shown, ["b", "c", "d", "e", "f"]);
        assert!(shown_subagents(&[]).is_empty());
    }

    /// A session's row and tab say its own state in the board's words: never a task's status.
    #[test]
    fn a_session_says_its_own_state() {
        use loomfox_core::task_state::TaskState;
        let face = |state: Option<&TaskState>, status, exit, code, question: Option<&str>, paused| {
            session_face(state, status, exit, code, question, paused, 0)
        };
        let working = TaskState::Working { detail: None };
        assert_eq!(face(Some(&working), SessionStatus::Idle, None, None, None, false), (Glyph::Working, "Working".into()));
        let asking = TaskState::NeedsYou { question: "Allow Bash?".into(), since: 0 };
        assert_eq!(face(Some(&asking), SessionStatus::Working, None, None, None, false), (Glyph::NeedsYou, "Needs you: Allow Bash?".into()));
        assert_eq!(face(None, SessionStatus::NeedsYou, None, None, Some("Which tone?"), false), (Glyph::NeedsYou, "Needs you: Which tone?".into()));
        assert_eq!(face(Some(&TaskState::Idle), SessionStatus::Idle, None, None, None, false), (Glyph::Idle, "Idle".into()));
        let jobs = TaskState::Monitoring { commands: vec!["npm run dev".into()] };
        assert_eq!(face(Some(&jobs), SessionStatus::Ready, None, None, None, false), (Glyph::Monitoring, "Monitoring: npm run dev".into()));
        // Its program ended with its tab still open: how it ended.
        assert_eq!(face(Some(&working), SessionStatus::Failed, Some(Some(2)), Some(2), None, false), (Glyph::Failed, "Failed: exit 2".into()));
        assert_eq!(face(None, SessionStatus::Ready, Some(Some(0)), None, None, false), (Glyph::Done, "Done".into()));
        assert_eq!(face(None, SessionStatus::Failed, Some(None), None, None, false), (Glyph::Interrupted, "Interrupted".into()));
        assert_eq!(face(None, SessionStatus::Failed, None, Some(1), None, false), (Glyph::Failed, "Failed: exit 1".into()));
        // A terminal at its prompt is idle; a paused bot's session is paused.
        assert_eq!(face(None, SessionStatus::Idle, None, None, None, false), (Glyph::Idle, "Idle".into()));
        assert_eq!(face(Some(&working), SessionStatus::Working, None, None, None, true), (Glyph::Paused, "Paused".into()));
        assert_eq!(face(Some(&TaskState::Done), SessionStatus::Ready, None, None, None, false), (Glyph::Done, "Done".into()));
        let quiet = TaskState::Unverified { since: 0, after_restart: false };
        assert_eq!(face(Some(&quiet), SessionStatus::Working, None, None, None, false).0, Glyph::NoUpdate);
        for status in [SessionStatus::Working, SessionStatus::NeedsYou, SessionStatus::Failed, SessionStatus::Ready, SessionStatus::Idle] {
            let (glyph, words) = face(None, status, None, None, None, false);
            assert!(!matches!(glyph, Glyph::Queued | Glyph::Review | Glyph::WaitingOn), "{status:?}");
            assert!(!words.contains("review") && !words.contains("Queued") && !words.contains("Closed"), "{words}");
        }
    }

    #[test]
    fn project_counts_read_as_words() {
        assert_eq!(project_count(1), "1 project");
        assert_eq!(project_count(8), "8 projects");
    }
}
