//! The sidebar's Projects section, after Orca's: the header ("Projects ⌄" with Activity, view
//! options, Add project and New task), the order and filters projects and tasks are shown in,
//! each project's menu (Rename, Reveal in Finder, Open in an editor, Copy path, Move up/down,
//! Hide, Remove), the Hidden projects list, and the Rename and Remove dialogs.

use loomfox_core::platform::RealPath;
use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, Entity, Focusable, PathPromptOptions, Window, div, prelude::*, px};
use loomfox_core::project::{self, ProjectKind};

use crate::shell::Shell;
use crate::shell::organisms::tasks::{SourceChoice, error_box};
use crate::data::ProjectView;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::checkbox::Checkbox;
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;
use crate::ui_state::{CompanyUi, ProjectOrder, UiState};

/// Editors "Open in" looks for, in this order.
const EDITORS: [&str; 4] = ["Cursor", "Visual Studio Code", "Zed", "Windsurf"];

/// The editors in /Applications. Checks name theirs in `LOOMFOX_SCREENSHOT_EDITORS`.
pub(in crate::shell) fn installed_editors() -> Vec<&'static str> {
    #[cfg(feature = "screenshot")]
    if let Some(names) = std::env::var_os("LOOMFOX_SCREENSHOT_EDITORS") {
        let names = names.to_string_lossy().to_string();
        return EDITORS.into_iter().filter(|name| names.split(',').any(|n| n.trim() == *name)).collect();
    }
    EDITORS.into_iter().filter(|name| Path::new("/Applications").join(format!("{name}.app")).exists()).collect()
}


pub(in crate::shell) struct RemoveForm {
    pub open: bool,
    pub project: usize,
    /// Also move the project's folder to the Trash (projects Loomfox made only).
    pub trash: bool,
    pub busy: bool,
    pub error: Option<String>,
}


pub(in crate::shell) struct ProjectsUi {
    pub state: UiState,
    /// The view options menu, the Add project menu, and the project whose menu is open.
    pub options_open: bool,
    pub add_open: bool,
    pub menu: Option<usize>,
    /// The group whose "⋯" menu is open.
    pub group_menu: Option<usize>,
    /// Add a project… from a group's menu: the group the next new project joins.
    pub add_to_group: Option<usize>,
    pub clone: crate::shell::organisms::clone_github::CloneUi,
    /// Companies mode's Add a project: its sheets, its toast and the New marks.
    pub add: crate::shell::organisms::add_project::AddUi,
    /// New empty project and New group.
    pub forms: crate::shell::organisms::project_forms::ProjectForms,
    pub remove: RemoveForm,
    /// The group whose name is being edited in the sidebar, and its field.
    pub group_edit: Option<usize>,
    pub group_name: Entity<TextInput>,
    /// The project Settings shows, if it shows one.
    pub settings_project: Option<usize>,
    pub settings_search: Entity<TextInput>,
    pub settings_name: Entity<TextInput>,
    /// Settings › Company: its name, and why the last rename was refused.
    pub company_name: Entity<TextInput>,
    pub company_error: Option<String>,
    pub settings_letters: Entity<TextInput>,
    pub settings_hex: Entity<TextInput>,
    /// The icon kind tab: Letters, Avatar, Icon or Emoji.
    pub settings_tab: usize,
    /// A line under the project's heading: why a save failed, or "Path copied."
    pub settings_error: Option<String>,
    /// Worktree setup: the command and the copy list (comma-separated), as typed.
    pub settings_setup: Entity<TextInput>,
    pub settings_copy: Entity<TextInput>,
    /// What a new worktree would get, read when the page opens and after each save.
    pub setup_plan: Option<loomfox_core::worktree_setup::Plan>,
    pub setup_review: Vec<(String, loomfox_core::worktree_setup::Copy)>,
    /// Why the setup wasn't saved.
    pub setup_error: Option<String>,
}

impl ProjectsUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            state: UiState::load(),
            options_open: false,
            add_open: false,
            menu: None,
            group_menu: None,
            add_to_group: None,
            clone: crate::shell::organisms::clone_github::CloneUi::new(cx),
            add: crate::shell::organisms::add_project::AddUi::new(cx),
            forms: crate::shell::organisms::project_forms::ProjectForms::new(cx),
            remove: RemoveForm { open: false, project: 0, trash: false, busy: false, error: None },
            group_edit: None,
            group_name: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("sidebar.group_name"))),
            settings_project: None,
            settings_search: cx.new(|cx| TextInput::new(cx).bare().placeholder("Search settings")),
            settings_name: cx.new(|cx| TextInput::new(cx).placeholder("Project name")),
            company_name: cx.new(|cx| TextInput::new(cx).placeholder("Company name")),
            company_error: None,
            settings_letters: cx.new(|cx| TextInput::new(cx).placeholder("AB")),
            settings_hex: cx.new(|cx| TextInput::new(cx).placeholder("#ff9a4b")),
            settings_tab: 0,
            settings_error: None,
            settings_setup: cx.new(|cx| TextInput::new(cx).placeholder("npm install")),
            settings_copy: cx.new(|cx| TextInput::new(cx).placeholder(".env, .env.local")),
            setup_plan: None,
            setup_review: Vec::new(),
            setup_error: None,
        }
    }
}

/// `projects` in the order the sidebar shows them: by the user's manual order (ids it doesn't
/// know follow in folder order), or by latest task activity, newest first.
pub(in crate::shell) fn ordered(projects: &[ProjectView], company: &crate::data::CompanyView, ui: &CompanyUi) -> Vec<usize> {
    let mut ixs: Vec<usize> = (0..projects.len()).collect();
    let manual = |ix: &usize| ui.order.iter().position(|id| *id == projects[*ix].id).unwrap_or(usize::MAX);
    ixs.sort_by_key(manual);
    if ui.view.project_order == ProjectOrder::Name {
        ixs.sort_by_key(|ix| projects[*ix].name.to_lowercase());
    }
    if ui.view.project_order == ProjectOrder::Recent {
        let latest = |ix: usize| {
            company
                .rows
                .iter()
                .filter(|row| row.project == ix)
                .filter_map(|row| row.task.as_ref().map(|task| task.updated.clone()))
                .max()
                .unwrap_or_default()
        };
        // Stable: projects with equal activity keep the manual order.
        ixs.sort_by_key(|ix| std::cmp::Reverse(latest(*ix)));
    }
    ixs
}

impl Shell {
    fn company_key(&self) -> Option<String> {
        self.current_company().map(|company| company.path.to_string_lossy().to_string())
    }

    /// How the current company is shown.
    pub(in crate::shell) fn company_ui(&self) -> CompanyUi {
        self.company_key().and_then(|key| self.projects.state.companies.get(&key).cloned()).unwrap_or_default()
    }

    /// Changes how the current company is shown, and remembers it.
    pub(in crate::shell) fn update_company_ui(&mut self, change: impl FnOnce(&mut CompanyUi), cx: &mut Context<Self>) {
        let Some(key) = self.company_key() else { return };
        change(self.projects.state.companies.entry(key).or_default());
        self.projects.state.save();
        cx.notify();
    }

    /// The projects listed in the sidebar, in order: not hidden, and in the project filter.
    pub(in crate::shell) fn listed_projects(&self) -> Vec<usize> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let ui = self.company_ui();
        ordered(&company.projects, company, &ui)
            .into_iter()
            .filter(|ix| {
                let project = &company.projects[*ix];
                !project.hidden && (ui.view.projects.is_empty() || ui.view.projects.contains(&project.id))
            })
            .collect()
    }

    /// Where the header's New task goes: the selected row's project, else the first listed code
    /// project.
    pub(in crate::shell) fn new_task_project(&self) -> Option<usize> {
        let company = self.current_company()?;
        let selected = self.selected_row().map(|row| row.project);
        selected.or_else(|| self.listed_projects().into_iter().find(|ix| company.projects[*ix].repo.is_some()))
    }

    /// The folder picker; the picked folder becomes a project at once (see `add_existing_folder`).
    pub(in crate::shell) fn browse_for_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "screenshot")]
        if let Some(path) = std::env::var_os("LOOMFOX_SCREENSHOT_PICK_FOLDER") {
            self.add_existing_folder(PathBuf::from(path), window, cx);
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add Project".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.add_existing_folder(path, window, cx));
        })
        .detach();
    }

    /// Browse folder…'s folder becomes a project at once, named for it (with " 2"… when the
    /// name is taken): a repository as code, anything else as a folder. One that already is a
    /// project is opened instead. Repository hooks stay off until allowed from the project menu.
    pub(in crate::shell) fn add_existing_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let canonical = path.real_path().unwrap_or_else(|_| path.clone());
        let taken = self.current_company().and_then(|company| {
            company.projects.iter().find(|project| {
                project.external.as_ref().and_then(|dir| dir.real_path().ok()).as_ref() == Some(&canonical)
            })
        });
        if let Some(folder) = taken.and_then(|project| project.external.clone()) {
            let row = self.row_path(&folder).unwrap_or(folder);
            self.select_worktree(Some(row), window, cx);
            return;
        }
        let form = &mut self.tasks.new_project;
        form.open = false;
        form.source = SourceChoice::Existing;
        form.kind = if path.join(".git").exists() { ProjectKind::Code } else { ProjectKind::Folder };
        form.folder = Some(path);
        form.trust_hooks = false;
        form.error = None;
        form.progress = None;
        self.create_project(window, cx);
    }

    /// Settings at project `ix`'s page.
    pub(in crate::shell) fn open_project_settings(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_section(crate::shell::pages::settings_page::SettingsSection::Project(ix), window, cx);
    }

    /// Puts group `ix`'s name in an inline field, all of it selected.
    pub(in crate::shell) fn start_group_edit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.company_ui().groups.get(ix).map(|group| group.name.clone()) else { return };
        self.projects.group_edit = Some(ix);
        self.projects.group_name.update(cx, |input, cx| {
            input.set_text(name, window, cx);
            input.select_all(window, cx);
        });
        let handle = self.projects.group_name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Ends the inline edit of a group's name: Return or a click away keeps it, Escape doesn't.
    pub(in crate::shell) fn finish_group_edit(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.group_edit.take() else { return };
        if keep {
            let name = self.projects.group_name.read(cx).text().to_string();
            self.update_company_ui(move |ui| ui.rename_group(ix, &name), cx);
        }
        cx.notify();
    }

    /// A project's header dropped on another's takes its place.
    pub(in crate::shell) fn drop_project_on(&mut self, dragged: usize, target: usize, cx: &mut Context<Self>) {
        let listed = self.listed_projects();
        let (Some(from), Some(to)) =
            (listed.iter().position(|ix| *ix == dragged), listed.iter().position(|ix| *ix == target))
        else {
            return;
        };
        if from != to {
            self.move_project(dragged, to as isize - from as isize, cx);
        }
    }

    /// Right-clicking a project's header opens its menu.
    pub(in crate::shell) fn on_project_right_click(
        &self,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
            this.projects.menu = Some(ix);
            cx.notify();
        })
    }

    /// Moves project `ix` `by` places up (negative) or down among the listed ones, in the manual
    /// order (a header dropped on another's).
    pub(in crate::shell) fn move_project(&mut self, ix: usize, by: isize, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let mut ids: Vec<String> = ordered(&company.projects, company, &self.company_ui())
            .into_iter()
            .map(|ix| company.projects[ix].id.clone())
            .collect();
        // Moving past hidden or filtered-out projects: swap with the next listed one.
        let listed: Vec<String> =
            self.listed_projects().into_iter().map(|ix| company.projects[ix].id.clone()).collect();
        let id = company.projects[ix].id.clone();
        let Some(at) = listed.iter().position(|other| *other == id) else { return };
        let Some(other) = at.checked_add_signed(by).and_then(|to| listed.get(to)).cloned() else { return };
        // Out of its place, then in at the other's: before it moving up, after it moving down.
        ids.retain(|x| *x != id);
        let Some(to) = ids.iter().position(|x| *x == other) else { return };
        ids.insert(if by > 0 { to + 1 } else { to }, id);
        self.update_company_ui(
            move |ui| {
                ui.order = ids;
                ui.view.project_order = ProjectOrder::Manual;
            },
            cx,
        );
    }

    pub(in crate::shell) fn set_project_hidden(&mut self, ix: usize, hidden: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let (path, id) = (company.path.clone(), company.projects[ix].id.clone());
        if let Err(error) = project::set_hidden(&path, &id, hidden) {
            self.tasks.error = Some(error);
        }
        self.reload(cx);
    }


    // Rename.

    // Remove.

    pub(in crate::shell) fn open_remove_project(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) {
        self.projects.remove = RemoveForm { open: true, project: ix, trash: false, busy: false, error: None };
        cx.notify();
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        // One removal at a time: a second press while it runs does nothing.
        if self.projects.remove.busy {
            return;
        }
        let Some(company) = self.current_company() else { return };
        let form = &self.projects.remove;
        let Some(project) = company.projects.get(form.project).cloned() else { return };
        let trash = if form.trash && project.external.is_none() {
            match project::trash_dir() {
                // Checks never reach the user's Trash.
                Some(_) if cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_TRASH_DIR").is_none() => {
                    self.projects.remove.error = Some("Set LOOMFOX_TRASH_DIR to move files in a check build.".into());
                    cx.notify();
                    return;
                },
                Some(dir) => Some(dir),
                None => {
                    self.projects.remove.error = Some("No Trash folder: HOME isn't set.".into());
                    cx.notify();
                    return;
                },
            }
        } else {
            None
        };
        // Its tabs' programs run in its folders: end them, as merge and discard do.
        let roots: Vec<PathBuf> =
            [Some(project.path.clone()), project.external.clone()].into_iter().flatten().collect();
        let paths: Vec<PathBuf> =
            self.tab_sets.keys().filter(|path| roots.iter().any(|root| path.starts_with(root))).cloned().collect();
        // Moving a folder to the Trash can take a while: off the UI thread, the dialog saying so.
        let (company_path, id) = (company.path.clone(), project.id.clone());
        self.projects.remove.busy = true;
        self.projects.remove.error = None;
        cx.notify();
        let job = cx.background_spawn(async move { project::remove(&company_path, &id, trash.as_deref()) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.project_removed(project.id, paths, result.map(|_| ()), cx));
        })
        .detach();
    }

    /// The removal of project `id` landed: its tabs end and the dialog closes, or it says why.
    fn project_removed(&mut self, id: String, paths: Vec<PathBuf>, result: Result<(), String>, cx: &mut Context<Self>) {
        self.projects.remove.busy = false;
        match result {
            Ok(()) => {
                for path in paths {
                    if let Some(set) = self.tab_sets.remove(&path) {
                        for tab in set.panes.into_values().flat_map(|pane| pane.tabs) {
                            if let Some(view) = tab.terminal() {
                                view.update(cx, |view, _| view.close());
                            }
                        }
                    }
                }
                self.projects.remove.open = false;
                self.update_company_ui(move |ui| ui.order.retain(|each| *each != id), cx);
                self.reload(cx);
            },
            Err(error) => self.projects.remove.error = Some(error),
        }
        cx.notify();
    }

    pub(in crate::shell) fn remove_project_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.projects.remove;
        let project = self.current_company().and_then(|company| company.projects.get(form.project));
        let name = project.map(|project| project.name.clone()).unwrap_or_default();
        let own = project.and_then(|project| project.external.clone());
        let folder = project.map(|project| project.path.clone()).unwrap_or_default();
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("remove-section-", &bounds))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("remove.line")),
            )
            .child(match &own {
                Some(own) => div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t!("remove.own_folder", folder = crate::shell::display_path(own)))
                    .into_any_element(),
                None => Checkbox::new("remove-trash", form.trash)
                    .label(t!("remove.also_trash"))
                    .description(t!("remove.trash_line", folder = crate::shell::display_path(&folder)))
                    .on_toggle({
                        let this = cx.entity().downgrade();
                        move |on, _, cx| {
                            let on = *on;
                            let _ = this.update(cx, |this, cx| {
                                this.projects.remove.trash = on;
                                cx.notify();
                            });
                        }
                    })
                    .into_any_element(),
            })
            .when_some(form.error.clone(), |this, error| this.child(error_box(error, theme)));
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("remove-footer-", &bounds))
            .child(Button::new("remove-cancel", t!("common.cancel")).variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.projects.remove.open = false;
                    cx.notify();
                },
            )))
            .child(
                Button::new(
                    "remove-confirm",
                    match (form.busy, form.trash) {
                        (true, true) => t!("remove.trashing"),
                        (true, false) => t!("remove.removing"),
                        (false, true) => t!("remove.confirm_trash"),
                        (false, false) => t!("remove.confirm"),
                    },
                )
                    .variant(ButtonVariant::Destructive)
                    .when(form.busy, |button| button.leading(crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 14.0, "remove-busy", theme, cx)))
                    .disabled(form.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_remove(cx))),
            );
        Dialog::new("remove-project", form.open)
            .width(px(480.0))
            .title(t!("remove.title", name = name))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.projects.remove.open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }
}

/// Shows `path` selected in Finder.
pub(in crate::shell) fn reveal(path: &Path) {
    run_open(&["-R".as_ref(), path.as_os_str()]);
}

/// Opens `path` in the default text editor.
pub(in crate::shell) fn open_text(path: &Path) {
    run_open(&["-t".as_ref(), path.as_os_str()]);
}

/// `/usr/bin/open` with `args`, not waited for.
fn run_open(args: &[&std::ffi::OsStr]) {
    if let Err(error) = loomfox_core::platform::command("/usr/bin/open").args(args).spawn() {
        eprintln!("loomfox: could not run open: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::ordered;
    use crate::data::{CompanyView, ProjectView, TaskRow, WorktreeRow};
    use crate::ui_state::{CompanyUi, ProjectOrder};

    fn project(id: &str) -> ProjectView {
        ProjectView {
            id: id.into(),
            name: id.into(),
            path: PathBuf::from(id),
            repo: None,
            external: None,
            hidden: false,
            hooks_off: false,
            icon: None,
            editor: None,
            land_on_main: None,
            lead: None,
            detached: None,
        }
    }

    fn task(project: usize, updated: &str) -> WorktreeRow {
        WorktreeRow {
            project,
            kind: loomfox_core::WorktreeKind::Linked,
            fox: None,
            label: String::new(),
            path: PathBuf::from(updated),
            exists: false,
            task: Some(TaskRow {
                key: "1".into(),
                n: Some(1),
                id: None,
                goal: None,
                parent: None,
                deps: Vec::new(),
                blocked: None,
                title: "Fix the calendar".into(),
                body: String::new(),
                status: loomfox_core::task::TaskStatus::Doing,
                agent: None,
                base: None,
                branch: None,
                ahead: None,
                legacy: false,
                updated: updated.into(),
                pr: None,
                merges_on_github: false,
                merged: None,
                archived: false,
                labels: Vec::new(),
            }),
        }
    }

    #[test]
    fn projects_follow_the_manual_order_or_recent_activity() {
        let projects = vec![project("booking"), project("research"), project("site")];
        let company = CompanyView {
            name: "Kitsune Studio".into(),
            initials: "KS".into(),
            icon: None,
            path: PathBuf::new(),
            globe: PathBuf::new(),
            foxes: Vec::new(),
            folder_grants: Vec::new(),
            profiles: Vec::new(),
            skills: Vec::new(),
            library: Vec::new(),
            projects: projects.clone(),
            folder_rows: Vec::new(),
            cancelled_rows: Vec::new(),
            rows: vec![task(0, "2026-12-01T10:00:00Z"), task(2, "2026-12-03T09:00:00Z")],
            home: Default::default(),
            channels: Vec::new(),
            archived_channels: Vec::new(),
            arrivals: Default::default(),
            runs: Default::default(),
            workflows: Vec::new(),
            reviewers: Default::default(),
            task_ids: Default::default(),
            workflow_runs: Default::default(),
            dispatch_usd: Default::default(),
            waitlist: None,
            lead: None,
            designs: Vec::new(),
        };
        let mut ui = CompanyUi::default();
        assert_eq!(ordered(&projects, &company, &ui), [0, 1, 2]);
        ui.order = vec!["site".into(), "booking".into()];
        assert_eq!(ordered(&projects, &company, &ui), [2, 0, 1], "unknown ids follow in folder order");
        ui.view.project_order = ProjectOrder::Name;
        assert_eq!(ordered(&projects, &company, &ui), [0, 1, 2]);
        ui.view.project_order = ProjectOrder::Recent;
        ui.order.clear();
        assert_eq!(ordered(&projects, &company, &ui), [2, 0, 1], "newest activity first; none last");
    }
}
