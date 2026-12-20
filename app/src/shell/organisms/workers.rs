//! The sidebar's Workers section, above Projects: You, then every fox in the company, each with
//! what it is doing now (its agent, status and task), its Doing and Review counts and its
//! budget warning. Selecting a worker shows only its tasks under Projects (the view's `fox`
//! filter, `GOD` for You) and opens its latest task. Each worker has a menu: New task for it,
//! Edit profile, Skills & memory, Pause or Resume its agents, Copy id.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{Context, Window};
use loomfox_core::fox::GOD;
use loomfox_core::WorktreeKind;

use crate::shell::Shell;
use crate::data::WorktreeRow;
use crate::tabs::OpenTab;
use crate::shell::organisms::terminal_view::Launch;

#[derive(Default)]
pub(in crate::shell) struct WorkersUi {
    /// The worker whose menu is open.
    pub menu: Option<String>,
    /// Foxes whose agents were paused from their menu.
    pub paused: HashSet<String>,
}

/// Whether `row` is one of `worker`'s: a fox's tasks, or for You the tasks with no fox and the
/// project shells.
pub(in crate::shell) fn belongs_to(worker: &str, row: &WorktreeRow) -> bool {
    if worker == GOD { row.fox.is_none() } else { row.task.is_some() && row.fox.as_deref() == Some(worker) }
}

impl Shell {

    /// Whether the user gave a name: their row reads "Alex (you)", else just "You".
    pub(in crate::shell) fn user_named(&self) -> bool {
        !self.projects.state.profile.name.trim().is_empty()
    }

    /// The label of the user's own row in Workers, for the click checks.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn you_row_label(&self) -> String {
        let name = self.user_label();
        if self.user_named() { format!("{name} (you)") } else { name }
    }

    // Actions.

    /// The project shell (You's row) in the selected row's project, else the first one.
    fn your_shell_row(&self) -> Option<PathBuf> {
        let company = self.current_company()?;
        let project = self.new_task_project();
        let mains = || company.rows.iter().filter(|row| row.task.is_none() && row.kind == WorktreeKind::Main);
        mains().find(|row| Some(row.project) == project).or_else(|| mains().next()).map(|row| row.path.clone())
    }

    pub(in crate::shell) fn new_task_for(&mut self, fox: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        match self.new_task_project() {
            Some(project) => {
                self.open_new_task(project, window, cx);
                self.assign_new_worktree(fox, cx);
            },
            None => self.open_new_project(window, cx),
        }
    }

    pub(in crate::shell) fn open_your_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.your_shell_row() else { return };
        self.select_worktree(Some(path), window, cx);
        self.new_tab(Launch::Shell, window, cx);
    }

    /// Stops (or continues) every agent running in the fox's task rows.
    pub(in crate::shell) fn set_worker_paused(&mut self, id: &str, paused: bool, cx: &mut Context<Self>) {
        let rows: Vec<PathBuf> =
            self.rows().iter().filter(|row| belongs_to(id, row)).map(|row| row.path.clone()).collect();
        for path in rows {
            let Some(set) = self.tab_sets.get(&path) else { continue };
            for tab in set.tabs().filter_map(OpenTab::terminal) {
                let view = tab.read(cx);
                if matches!(view.launch(), Launch::Agent(_)) {
                    view.set_paused(paused);
                }
            }
        }
        if paused {
            self.workers.paused.insert(id.to_string());
        } else {
            self.workers.paused.remove(id);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use loomfox_core::WorktreeKind;
    use loomfox_core::fox::GOD;

    

    use super::belongs_to;
    use crate::data::{TaskRow, WorktreeRow};

    fn row(fox: Option<&str>, task: bool) -> WorktreeRow {
        WorktreeRow {
            project: 0,
            kind: if task { WorktreeKind::Linked } else { WorktreeKind::Main },
            fox: fox.map(str::to_string),
            label: "main".into(),
            path: PathBuf::from("/l/booking/repo"),
            exists: true,
            task: task.then(|| TaskRow {
                key: "1".into(),
                n: Some(1),
                id: None,
                goal: None,
                parent: None,
                deps: Vec::new(),
                blocked: None,
                title: "Fix the booking calendar's time zones".into(),
                body: String::new(),
                status: Default::default(),
                agent: None,
                base: None,
                branch: None,
                ahead: None,
                legacy: false,
                updated: String::new(),
                pr: None,
                merges_on_github: false,
                merged: None,
                archived: false,
                labels: Vec::new(),
            }),
        }
    }

    #[test]
    fn a_worker_owns_its_tasks_and_you_own_the_rest() {
        let (shell, unassigned, ren) = (row(None, false), row(None, true), row(Some("ren"), true));
        assert!(belongs_to(GOD, &shell) && belongs_to(GOD, &unassigned) && !belongs_to(GOD, &ren));
        assert!(belongs_to("ren", &ren) && !belongs_to("ren", &shell) && !belongs_to("kit", &ren));
    }
}

