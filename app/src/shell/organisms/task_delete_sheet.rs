//! Deleting tasks: the Delete sheet (what goes: the task, its chat and sessions' links, its
//! folder, its branch, its sub-tasks, the tasks that wait for it), "Stop sessions and delete"
//! while one runs on it, and the Undo toast after. The work itself is
//! `loomfox_core::task_delete`.
//!
//! The sheet opens from a task's ⋯ (its page, its row or card on the Tasks page, a sub-task's
//! row), or from Delete with tasks picked on the Tasks page. Nothing is deleted without the
//! press on the sheet's own button.

use std::path::PathBuf;

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use loomfox_core::task_delete::{Deleted, Options, Preview, TaskRef};

use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::organisms::org_side::action_pill;
use crate::shell::pages::onboarding::probed;
use crate::shell::pages::org_chart::hex;
use crate::shell::templates::companies::{Page, and_list, error_line};
use crate::tokens::brand;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dialog::Dialog;

/// How long Undo shows after a delete.
const UNDO_SECS: u64 = 10;
/// How long "Stop sessions and delete" waits for them to end.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(6);
/// The uncommitted files a line names before "…".
const FILES_SHOWN: usize = 6;

/// One task the sheet deletes.
#[derive(Clone, Debug)]
pub(in crate::shell) struct Target {
    /// Its project's folder.
    pub path: PathBuf,
    pub preview: Preview,
}

/// The open Delete sheet.
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct DeleteSheet {
    /// The company it was opened in: it acts only there.
    pub company: PathBuf,
    pub targets: Vec<Target>,
    /// The approvals linked to them, by number: none may be being decided.
    pub approvals: Vec<u32>,
    /// The approvals linked to the tasks under them: checked too unless they are kept.
    pub below_approvals: Vec<u32>,
    pub keep_subtasks: bool,
    /// Stopping sessions or deleting, off the UI thread.
    pub busy: bool,
    pub stopping: bool,
    pub error: Option<String>,
}

/// The last delete, while Undo shows.
#[derive(Clone, Debug)]
pub(in crate::shell) struct DeleteUndo {
    /// The company they were deleted from: Undo works only there.
    pub company: PathBuf,
    pub deleted: Vec<Deleted>,
    pub left: u64,
    pub generation: u64,
}

/// `files`, the first few, then "…".
fn some_files(files: &[String]) -> String {
    let mut shown: Vec<String> = files.iter().take(FILES_SHOWN).cloned().collect();
    if files.len() > FILES_SHOWN {
        shown.push("…".into());
    }
    and_list(&shown)
}

/// Every task the sheet would take: the targets, and the tasks under them unless kept.
fn taken(sheet: &DeleteSheet) -> Vec<TaskRef> {
    let mut out: Vec<TaskRef> = Vec::new();
    for target in &sheet.targets {
        let under = if sheet.keep_subtasks { Vec::new() } else { target.preview.below.clone() };
        for each in std::iter::once(target.preview.task.clone()).chain(under) {
            if !out.contains(&each) {
                out.push(each);
            }
        }
    }
    out
}

/// The session files running now on a task the sheet would take, with the first one's task.
fn running(company: &CompanyView, sheet: &DeleteSheet) -> (Vec<PathBuf>, Option<String>) {
    let now = loomfox_core::time::now_secs();
    let tasks = taken(sheet);
    let mut files = Vec::new();
    let mut first = None;
    for open in &company.home.sessions {
        let Some(task) = tasks.iter().find(|task| open.session.project == task.project && open.session.task.as_deref() == Some(task.key.as_str())) else { continue };
        if open.state.face(now).running {
            first.get_or_insert_with(|| task.label());
            files.push(open.session.file.clone());
        }
    }
    (files, first)
}

/// Why the sheet can't delete now: an approval of one of its tasks is being decided.
fn deciding(shell: &Shell, sheet: &DeleteSheet) -> Option<String> {
    let below: &[u32] = if sheet.keep_subtasks { &[] } else { &sheet.below_approvals };
    let busy = sheet.approvals.iter().chain(below).any(|n| shell.co.nyd.decisions.busy(&sheet.company, *n));
    busy.then(|| t!("del.deciding", id = sheet.targets.first().map(|target| target.preview.task.label()).unwrap_or_default()).into_owned())
}

fn core_company(company: &CompanyView) -> loomfox_core::Company {
    loomfox_core::Company {
        id: company.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        name: company.name.clone(),
        path: company.path.clone(),
    }
}

impl Shell {
    /// Opens the Delete sheet for tasks `tasks` (each its project's id and key) of the company
    /// shown. A task asked for twice, or that can't be deleted (a folder from before tasks),
    /// is left out; with none left, nothing opens.
    pub(in crate::shell) fn open_delete_tasks(&mut self, tasks: Vec<(String, String)>, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let core = core_company(company);
        let mut sheet = DeleteSheet { company: company.path.clone(), ..DeleteSheet::default() };
        let mut error = None;
        for (project_id, key) in tasks {
            let Some(project) = company.projects.iter().find(|project| project.id == project_id) else { continue };
            let project = loomfox_core::Project::open(project.path.clone());
            match loomfox_core::task_delete::preview(&core, &project, &key) {
                Ok(preview) => {
                    if sheet.targets.iter().any(|target| target.preview.task == preview.task) {
                        continue;
                    }
                    if let Ok(found) = loomfox_core::task::get(&project, &[], &key) {
                        sheet.approvals.extend(loomfox_core::task_delete::approvals_of(&core, &project, &found));
                    }
                    for under in &preview.below {
                        let Some(view) = company.projects.iter().find(|view| view.id == under.project) else { continue };
                        let at = loomfox_core::Project::open(view.path.clone());
                        if let Ok(found) = loomfox_core::task::get(&at, &[], &under.key) {
                            sheet.below_approvals.extend(loomfox_core::task_delete::approvals_of(&core, &at, &found));
                        }
                    }
                    sheet.targets.push(Target { path: project.path.clone(), preview });
                },
                Err(why) => error = Some(why),
            }
        }
        if sheet.targets.is_empty() {
            self.co.error = error;
        } else {
            self.co.task_delete = Some(sheet);
        }
        cx.notify();
    }

    /// The sheet's button: stops the sessions running on its tasks first when `stop`, then
    /// deletes them off the UI thread and shows Undo.
    fn confirm_delete(&mut self, stop: bool, cx: &mut Context<Self>) {
        let Some(sheet) = self.co.task_delete.clone() else { return };
        if sheet.busy {
            return;
        }
        let Some(company) = self.current_company().filter(|company| company.path == sheet.company) else {
            self.co.task_delete = None;
            cx.notify();
            return;
        };
        let refuse = |this: &mut Self, why: String, cx: &mut Context<Self>| {
            if let Some(open) = this.co.task_delete.as_mut() {
                open.error = Some(why);
            }
            cx.notify();
        };
        if let Some(busy) = deciding(self, &sheet) {
            return refuse(self, busy, cx);
        }
        let Some(trash) = loomfox_core::project::trash_dir() else { return refuse(self, t!("del.no_trash").into_owned(), cx) };
        let (live, first) = running(company, &sheet);
        if !live.is_empty() && !stop {
            return refuse(self, t!("del.running", id = first.unwrap_or_default()).into_owned(), cx);
        }
        let core = core_company(company);
        // Without the host, whether a session runs on them can't be said: nothing goes.
        let Some(host) = crate::host::shared() else { return refuse(self, t!("del.no_check").into_owned(), cx) };
        if let Some(open) = self.co.task_delete.as_mut() {
            open.busy = true;
            open.stopping = !live.is_empty();
            open.error = None;
        }
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            // What runs now, as the host says: what the app showed may lag.
            // Any it lists that the app didn't show still stops the delete (the core checks).
            let listed = host.list().map_err(|error| error.to_string())?;
            let ours = |info: &loomfox_host::Info| info.exited.is_none() && info.meta["session"].as_str().is_some_and(|file| live.iter().any(|live| live.as_os_str() == file));
            for info in listed.iter().filter(|info| ours(info)) {
                let _ = host.kill_session(info.id);
            }
            let until = std::time::Instant::now() + STOP_WAIT;
            let mut still = loomfox_host::settle::live_files(&listed);
            while still.iter().any(|file| live.contains(file)) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(150));
                still = loomfox_host::settle::live_files(&host.list().map_err(|error| error.to_string())?);
            }
            // Asked to stop and one didn't: say so, and delete nothing.
            if still.iter().any(|file| live.contains(file)) {
                return Err(t!("del.not_stopped", id = first.clone().unwrap_or_default()).into_owned());
            }
            let options = Options { keep_subtasks: sheet.keep_subtasks, running: still };
            let mut done: Vec<Deleted> = Vec::new();
            let mut failed: Vec<String> = Vec::new();
            for target in &sheet.targets {
                // Already gone with a task above it.
                if done.iter().any(|deleted| deleted.gone.iter().any(|one| one.task == target.preview.task)) {
                    continue;
                }
                let project = loomfox_core::Project::open(target.path.clone());
                match loomfox_core::task_delete::delete(&core, &project, &target.preview.task.key, &options, &trash) {
                    Ok(deleted) => done.push(deleted),
                    Err(error) => failed.push(error),
                }
            }
            Ok::<_, String>((done, failed))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((done, failed)) => {
                        let gone: Vec<(String, String)> =
                            done.iter().flat_map(|deleted| deleted.gone.iter().map(|one| (one.task.project.clone(), one.task.key.clone()))).collect();
                        if failed.is_empty() {
                            this.co.task_delete = None;
                        } else if let Some(open) = this.co.task_delete.as_mut() {
                            open.busy = false;
                            open.stopping = false;
                            open.error = Some(failed.join(" "));
                        }
                        let picked: Vec<String> = gone.iter().map(|(project, key)| format!("{project}/{key}")).collect();
                        this.tk.sel.picked.retain(|uid| !picked.contains(uid));
                        if this.co.page == Page::Task && this.tp.target.as_ref().is_some_and(|target| gone.contains(target)) {
                            this.tp.target = None;
                            this.task_page_back(cx);
                        }
                        // Tasks that still name what went, as they couldn't be changed.
                        let missed: Vec<String> = done.iter().flat_map(|deleted| deleted.missed.clone()).collect();
                        if !missed.is_empty() {
                            this.flash(missed.join(" "), cx);
                        }
                        if !done.is_empty() {
                            let company = done[0].company.clone();
                            this.show_delete_undo(company, done, cx);
                        }
                    },
                    Err(error) => {
                        if let Some(open) = this.co.task_delete.as_mut() {
                            open.busy = false;
                            open.stopping = false;
                            open.error = Some(error);
                        }
                    },
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn show_delete_undo(&mut self, company: PathBuf, deleted: Vec<Deleted>, cx: &mut Context<Self>) {
        self.co.task_delete_gen += 1;
        let generation = self.co.task_delete_gen;
        self.co.task_delete_undo = Some(DeleteUndo { company, deleted, left: UNDO_SECS, generation });
        cx.spawn(async move |this, cx| {
            for _ in 0..UNDO_SECS {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let going = this
                    .update(cx, |this, cx| match this.co.task_delete_undo.as_mut() {
                        Some(undo) if undo.generation == generation => {
                            undo.left = undo.left.saturating_sub(1);
                            if undo.left == 0 {
                                this.co.task_delete_undo = None;
                            }
                            cx.notify();
                            true
                        },
                        _ => false,
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }

    /// The toast's Undo: while it shows, brings back the tasks deleted a moment ago, from what
    /// the delete returned, in the company they were deleted from. After it, they stay in the
    /// Trash.
    pub(in crate::shell) fn undo_delete(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.co.task_delete_undo.take() else { return };
        let label = undo.deleted.first().map(|deleted| deleted.task.label()).unwrap_or_default();
        let here = self.current_company().is_some_and(|company| company.path == undo.company && undo.deleted.iter().all(|deleted| deleted.company == undo.company));
        let core = loomfox_core::Company::open(&undo.company).filter(|_| here);
        self.co.error = match (core, loomfox_core::project::trash_dir()) {
            (None, _) => Some(t!("del.not_here", id = label).into_owned()),
            (_, None) => Some(t!("del.no_trash").into_owned()),
            (Some(core), Some(trash)) => {
                let failed: Vec<String> = undo.deleted.iter().rev().filter_map(|deleted| loomfox_core::task_delete::undo(&core, deleted, &trash).err()).collect();
                (!failed.is_empty()).then(|| failed.join(" "))
            },
        };
        self.reload(cx);
        cx.notify();
    }

    /// Closes the Delete sheet and drops Undo: on a switch of company or globe, nothing opened
    /// for one company acts on another.
    pub(in crate::shell) fn clear_delete_state(&mut self) {
        self.co.task_delete = None;
        self.co.task_delete_undo = None;
    }

    /// The Delete sheet, drawn over every company page.
    pub(in crate::shell) fn delete_task_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let company = self.current_company();
        let sheet = self.co.task_delete.as_ref().filter(|sheet| company.is_some_and(|company| company.path == sheet.company));
        let (Some(company), Some(sheet)) = (company, sheet) else {
            return Dialog::new("task-delete", false).into_any_element();
        };
        let lines = sheet_lines(sheet);
        let bullet = |line: String| div().flex().gap_2().child(div().text_color(theme.muted_foreground).child("•")).child(div().flex_1().min_w_0().child(line));
        let list = div().flex().flex_col().gap_1().text_sm().text_color(brand::cream()).children(lines.into_iter().map(bullet));

        let subtasks: usize = sheet.targets.iter().map(|target| target.preview.subtasks.len()).sum();
        let picks = (subtasks > 0).then(|| {
            let key = if sheet.targets.len() == 1 { "del.subtasks" } else { "del.subtasks_many" };
            let rows = [(false, t!("del.subs_delete").into_owned()), (true, t!("del.subs_keep").into_owned())].into_iter().enumerate().map(|(ix, (keep, label))| {
                let picked = sheet.keep_subtasks == keep;
                probed(
                    format!("task-delete-subs-{ix}"),
                    div()
                        .id(("task-delete-subs", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(if picked { brand::fox_orange() } else { hex(0x2c2c30) })
                        .when(picked, |this| this.bg(hex(0x1f1610)))
                        .cursor_pointer()
                        .hover(|this| this.border_color(hex(0x4a4a4e)))
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(brand::cream()).child(label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(sheet) = this.co.task_delete.as_mut() {
                                sheet.keep_subtasks = keep;
                            }
                            cx.notify();
                        })),
                )
            });
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(crate::i18n::count(subtasks, key)))
                .child(div().flex().flex_col().gap_1().children(rows))
        });

        let first = sheet.targets.first().map(|target| target.preview.task.label()).unwrap_or_default();
        let (live, running_on) = running(company, sheet);
        let blocked = deciding(self, sheet);
        let notice = blocked.clone().or_else(|| sheet.error.clone()).or_else(|| running_on.as_ref().map(|id| t!("del.running", id = id).into_owned()));
        let stop = !live.is_empty();
        let button = if sheet.stopping {
            t!("del.stopping").into_owned()
        } else if stop {
            t!("del.stop_and_delete").into_owned()
        } else if sheet.targets.len() == 1 {
            t!("del.button", id = first).into_owned()
        } else {
            t!("del.button_many", count = sheet.targets.len()).into_owned()
        };
        let title = if sheet.targets.len() == 1 { t!("del.title", id = first).into_owned() } else { t!("del.title_many", count = sheet.targets.len()).into_owned() };
        let footer = div()
            .flex()
            .gap_2()
            .child(Button::new("task-delete-cancel", t!("common.cancel").to_string()).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, _, cx| {
                if !this.co.task_delete.as_ref().is_some_and(|sheet| sheet.busy) {
                    this.co.task_delete = None;
                }
                cx.notify();
            })))
            .child(probed(
                "task-delete-confirm",
                Button::new("task-delete-confirm", button)
                    .variant(ButtonVariant::Destructive)
                    .disabled(blocked.is_some() || sheet.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm_delete(stop, cx))),
            ));
        Dialog::new("task-delete", true)
            .width(px(480.0))
            .title(title)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open && !this.co.task_delete.as_ref().is_some_and(|sheet| sheet.busy) {
                    this.co.task_delete = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(list)
                    .children(picks)
                    .child(div().text_sm().line_height(gpui::relative(1.5)).text_color(theme.muted_foreground).child(t!("del.trash").to_string()))
                    .children(notice.map(|notice| error_line(notice, theme))),
            )
            .footer(footer)
            .into_any_element()
    }

    /// "FRG-12 is in the Trash. Its branch is kept as trash/FRG-12. · Undo · 10 s".
    pub(in crate::shell) fn delete_task_toast(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let here = self.current_company().map(|company| company.path.clone());
        let Some(undo) = self.co.task_delete_undo.as_ref().filter(|undo| here.as_ref() == Some(&undo.company)) else { return div().into_any_element() };
        let text = match undo.deleted.as_slice() {
            [one] => match one.kept_branch() {
                Some(kept) => t!("del.toast_kept", id = one.task.label(), kept = kept).into_owned(),
                None => t!("del.toast", id = one.task.label()).into_owned(),
            },
            many => t!("del.toast_many", count = many.len()).into_owned(),
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(22.0))
            .flex()
            .justify_center()
            .child(probed(
                "task-delete-toast",
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .pl(px(16.0))
                    .pr(px(12.0))
                    .py(px(10.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(hex(0x3a3a3d))
                    .bg(hex(0x1b1b1e))
                    .shadow_lg()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hex(0xf6f5f4))
                    .whitespace_nowrap()
                    .child(SharedString::from(text))
                    .child(probed(
                        "task-delete-undo",
                        action_pill("task-delete-undo", t!("del.undo").to_string(), false).ml(px(6.0)).on_click(cx.listener(|this, _, _, cx| this.undo_delete(cx))),
                    ))
                    .child(div().text_size(px(12.0)).text_color(theme.muted_foreground).child(format!("{} s", undo.left))),
            ))
            .into_any_element()
    }
}

/// What the sheet says goes, one line each.
pub(in crate::shell) fn sheet_lines(sheet: &DeleteSheet) -> Vec<String> {
    let base = |preview: &Preview| preview.base.clone().unwrap_or_else(|| t!("del.its_base").into_owned());
    let mut lines: Vec<String> = Vec::new();
    let labels: Vec<TaskRef> = sheet.targets.iter().map(|target| target.preview.task.clone()).collect();
    if let [target] = sheet.targets.as_slice() {
        let p = &target.preview;
        lines.push(t!("del.what").into_owned());
        if p.folder.is_some() {
            lines.push(if p.dirty.is_empty() { t!("del.folder").into_owned() } else { t!("del.folder_dirty", files = some_files(&p.dirty)).into_owned() });
        }
        match (&p.branch, &p.kept_as, &p.left_branch) {
            (Some(branch), Some(kept), _) if p.unmerged > 0 => lines.push(t!("del.branch_kept", branch = branch, base = base(p), kept = kept).into_owned()),
            (Some(branch), Some(kept), _) => lines.push(t!("del.branch_goes", branch = branch, base = base(p), kept = kept).into_owned()),
            (_, _, Some(left)) => lines.push(t!("del.branch_left", branch = left).into_owned()),
            _ => {},
        }
    } else {
        lines.push(t!("del.what_many").into_owned());
        if sheet.targets.iter().any(|target| target.preview.folder.is_some()) {
            lines.push(t!("del.folders_many").into_owned());
        }
        let mut renamed = false;
        for target in &sheet.targets {
            let p = &target.preview;
            if !p.dirty.is_empty() {
                lines.push(t!("del.p_folder_dirty", id = p.task.label(), files = some_files(&p.dirty)).into_owned());
            }
            match (&p.branch, &p.kept_as, &p.left_branch) {
                (Some(branch), Some(kept), _) if p.unmerged > 0 => {
                    lines.push(t!("del.p_branch_kept", id = p.task.label(), branch = branch, base = base(p), kept = kept).into_owned())
                },
                (_, Some(_), _) => renamed = true,
                (_, _, Some(left)) => lines.push(t!("del.p_branch_left", id = p.task.label(), branch = left).into_owned()),
                _ => {},
            }
        }
        if renamed {
            lines.push(t!("del.branches_go").into_owned());
        }
    }
    let mut waiting: Vec<String> = Vec::new();
    for target in &sheet.targets {
        for each in &target.preview.dependents {
            let label = each.label();
            if !labels.contains(each) && !waiting.contains(&label) {
                waiting.push(label);
            }
        }
    }
    if !waiting.is_empty() {
        let key = if waiting.len() == 1 { "del.waits_one" } else { "del.waits_other" };
        lines.push(t!(key, tasks = and_list(&waiting)).into_owned());
    }
    lines
}

#[cfg(test)]
mod tests {
    use loomfox_core::task_delete::{Preview, TaskRef};

    use super::{DeleteSheet, Target, sheet_lines};

    fn task(key: &str) -> TaskRef {
        TaskRef { project: "booking".into(), key: key.into(), id: Some(format!("FRG-{key}")), title: "T".into() }
    }

    /// The sheet names what goes: the folder with its uncommitted files, the branch kept under
    /// its Trash name with the base it isn't merged into, and who stops waiting.
    #[test]
    fn the_sheet_says_what_goes() {
        let preview = Preview {
            task: task("12"),
            folder: Some("/tmp/x".into()),
            dirty: vec!["a.txt".into()],
            branch: Some("task/12-x".into()),
            base: Some("main".into()),
            unmerged: 2,
            kept_as: Some("trash/FRG-12".into()),
            dependents: vec![task("14")],
            ..Preview::default()
        };
        let sheet = DeleteSheet { targets: vec![Target { path: "/tmp/p".into(), preview }], ..DeleteSheet::default() };
        let text = sheet_lines(&sheet).join("\n");
        assert!(text.contains("a.txt"), "{text}");
        assert!(text.contains("task/12-x has commits not merged into main. It is kept as trash/FRG-12."), "{text}");
        assert!(text.contains("FRG-14 waits for it. It stops waiting."), "{text}");
        assert!(!text.contains("Nobody"), "{text}");
    }
}
