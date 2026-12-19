//! Git and macOS blocks on an approval's page: git couldn't reach a host for a project on a
//! certificate or a sign-in (Retry, Use my shell's setup, Open in Terminal), or macOS keeps a
//! bot out of a protected folder (Open System Settings, Move it out). Not now sets either
//! aside. A macOS block is watched ([`Shell::watch_macos`]): once macOS lets Loomfox in, its
//! button is Start again, which closes it and opens the task to start it the usual way. Nothing
//! starts by itself.

use std::path::{Path, PathBuf};

use gpui::{Context, Div, Window, div, prelude::*, px};
use loomfox_core::approval::{AccessKind, AccessRequest, Approval, Kind, Status};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::kbd::Kbd;

/// A git or macOS block still waiting on you: its own buttons, no Allow.
pub(in crate::shell) fn blocker_ask(item: &Approval) -> Option<&AccessRequest> {
    item.access.as_ref().filter(|ask| item.kind == Kind::Access && matches!(ask.kind, AccessKind::Git | AccessKind::Macos))
}

/// Opens `target` (a folder, or System Settings' page) with macOS's `open`, with `args` first.
fn open_with(args: &[&str], target: &str) -> Result<(), String> {
    if cfg!(feature = "screenshot") {
        eprintln!("loomfox: would open {args:?} {target}");
        return Ok(());
    }
    loomfox_core::platform::command("open").args(args).arg(target).spawn().map(|_| ()).map_err(|error| error.to_string())
}

impl Shell {
    /// The buttons of a git or macOS block, and the line under them.
    pub(in crate::shell) fn blocker_buttons(&self, item: &Approval, ask: &AccessRequest, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let n = item.n;
        let busy = self.current_company().is_some_and(|company| self.co.nyd.decisions.busy(&company.path, n));
        let not_now = probed(
            "card-decline",
            Button::new("card-decline", t!("needs.not_now"))
                .variant(ButtonVariant::Ghost)
                .disabled(busy)
                .trailing(Kbd::new("esc"))
                .on_click(cx.listener(move |this, _, _, cx| this.decide_here(n, Status::Declined, cx))),
        );
        let place = ask.place.clone();
        let row = div().flex().flex_wrap().items_center().gap(px(8.0));
        let (row, line) = match ask.kind {
            AccessKind::Git => {
                let push = ask.op == "push";
                let shell = self.current_company().and_then(|company| company.projects.iter().find(|project| Some(&project.id) == ask.project.as_ref()).map(|project| project.path.clone()));
                let uses_shell = shell.as_deref().is_some_and(loomfox_core::blockers::uses_shell_setup);
                let row = row
                    .child(probed(
                        "card-approve",
                        Button::new("card-approve", if busy { t!("appr.git_retrying").into_owned() } else if push { t!("appr.git_check").into_owned() } else { t!("appr.git_retry").into_owned() })
                            .leading(icon(CHECK).size(px(14.0)).text_color(brand::ink()))
                            .trailing(Kbd::new("⌘↵"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.retry_git_here(n, false, cx))),
                    ))
                    .when(!uses_shell && ask.problem != "ssh_key", |row| {
                        row.child(probed(
                            "card-shell",
                            Button::new("card-shell", t!("appr.git_shell"))
                                .variant(ButtonVariant::Outline)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| this.retry_git_here(n, true, cx))),
                        ))
                    })
                    .child(probed(
                        "card-terminal",
                        Button::new("card-terminal", t!("appr.git_terminal", place = place))
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(move |this, _, _, cx| this.open_terminal_here(n, cx))),
                    ))
                    .child(not_now);
                let line = match (push, uses_shell) {
                    (true, _) => t!("appr.git_push_footnote").into_owned(),
                    (false, true) => t!("appr.git_uses_shell").into_owned(),
                    (false, false) => t!("appr.git_footnote").into_owned(),
                };
                (row, line)
            },
            _ => {
                let folder = ask.problem.clone();
                let allowed = self.macos_allows(n);
                let primary = if allowed {
                    Button::new("card-approve", t!("appr.macos_start_again")).on_click(cx.listener(move |this, _, window, cx| this.start_again_here(n, window, cx)))
                } else {
                    Button::new("card-approve", t!("appr.macos_settings")).on_click(cx.listener(|this, _, _, cx| this.open_macos_settings(cx)))
                };
                let row = row
                    .child(probed("card-approve", primary.leading(icon(CHECK).size(px(14.0)).text_color(brand::ink())).trailing(Kbd::new("⌘↵"))))
                    .child(probed(
                        "card-move",
                        Button::new("card-move", t!("appr.macos_move", place = place, folder = folder))
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(move |this, _, _, cx| this.reveal_blocked(n, cx))),
                    ))
                    .child(not_now);
                let who = self.current_company().and_then(|company| company.profile(&ask.fox)).map(|fox| fox.name.clone()).unwrap_or_else(|| ask.fox.clone());
                let line = if allowed { t!("appr.macos_now_allowed", who = who) } else { t!("appr.macos_footnote", who = who) };
                (row, line.into_owned())
            },
        };
        div().flex().flex_col().gap(px(10.0)).child(row).child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(line))
    }

    /// The git request `n` of the company shown.
    fn blocker_item(&self, n: u32) -> Option<(PathBuf, Approval)> {
        let company = self.current_company()?;
        let item = company.home.approvals.iter().find(|item| item.n == n && blocker_ask(item).is_some())?.clone();
        Some((company.path.clone(), item))
    }

    /// Retry on a git request, off the UI thread; with `shell`, first "Use my shell's setup" for
    /// its project (your choice, kept for that project only).
    pub(in crate::shell) fn retry_git_here(&mut self, n: u32, shell: bool, cx: &mut Context<Self>) {
        let Some((company, item)) = self.blocker_item(n) else { return };
        if !self.co.nyd.decisions.begin(&company, n, crate::shell::pages::approval_detail::now_ms()) {
            return;
        }
        cx.notify();
        let job = cx.background_executor().spawn({
            let company = company.clone();
            async move {
                if shell {
                    let (project, _) = loomfox_core::approval::blocks::git_place(&company, &item)?;
                    loomfox_core::blockers::use_shell_setup(&project.path)?;
                }
                loomfox_core::approval::blocks::retry_git(&company, &item)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(true) => this.flash(t!("appr.git_works").into_owned(), cx),
                    Ok(false) => this.flash(t!("appr.git_push_next").into_owned(), cx),
                    Err(error) => this.co.error = Some(error),
                }
                this.reload(cx);
                this.co.nyd.decisions.finish(&company, n, crate::shell::pages::approval_detail::now_ms());
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens Terminal at the git request's repository, where you sign in or check the key.
    fn open_terminal_here(&mut self, n: u32, cx: &mut Context<Self>) {
        let Some((company, item)) = self.blocker_item(n) else { return };
        // Terminal runs a `.command` file it is handed: only a folder is opened.
        let result = loomfox_core::approval::blocks::git_place(&company, &item).and_then(|(_, repo)| {
            let repo = repo.canonicalize().map_err(|error| error.to_string())?;
            if !repo.is_dir() || !repo.is_absolute() {
                return Err(t!("appr.git_no_repo").into_owned());
            }
            open_with(&["-a", "Terminal"], &repo.to_string_lossy())
        });
        self.co.error = result.err();
        cx.notify();
    }

    /// System Settings at Privacy & Security › Files and Folders.
    pub(in crate::shell) fn open_macos_settings(&mut self, cx: &mut Context<Self>) {
        self.co.error = open_with(&[], loomfox_core::blockers::FILES_AND_FOLDERS_URL).err();
        cx.notify();
    }

    /// Shows the blocked folder in Finder, to move it out of the protected one yourself.
    fn reveal_blocked(&mut self, n: u32, cx: &mut Context<Self>) {
        let Some((_, item)) = self.blocker_item(n) else { return };
        let Some(ask) = item.access.as_ref() else { return };
        // The target is read from the company folder: only an absolute folder is shown.
        let target = Path::new(&ask.target);
        self.co.error = if target.is_absolute() && ask.target.starts_with('/') && target.is_dir() {
            open_with(&["-R"], &ask.target).err()
        } else {
            Some(t!("appr.macos_no_folder").into_owned())
        };
        cx.notify();
    }

    /// Whether macOS lets Loomfox into the folder of macOS request `n` of the company shown, as
    /// the last check found ([`Shell::watch_macos`]).
    pub(in crate::shell) fn macos_allows(&self, n: u32) -> bool {
        self.current_company().is_some_and(|company| self.co.macos_ok.contains(&(company.path.clone(), n)))
    }

    /// Start again on a macOS request macOS lets Loomfox into now: it closes, and its task (else
    /// its project) opens, to start it the usual way. Nothing starts here.
    pub(in crate::shell) fn start_again_here(&mut self, n: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, item)) = self.blocker_item(n) else { return };
        let Some(ask) = item.access.clone() else { return };
        if !loomfox_core::approval::blocks::macos_lets_in(Path::new(&ask.target)) {
            self.co.error = Some(t!("appr.macos_still_blocked").into_owned());
            cx.notify();
            return;
        }
        if let Err(error) = loomfox_core::approval::blocks::macos_granted(&item) {
            self.co.error = Some(error);
            cx.notify();
            return;
        }
        self.reload(cx);
        match (ask.task.as_deref(), ask.project.as_deref()) {
            (Some(task), _) => self.open_task_id(task, window, cx),
            (None, Some(project)) => self.open_project_page(project, cx),
            (None, None) => {},
        }
        self.flash(t!("appr.macos_start_here").into_owned(), cx);
        cx.notify();
    }

    /// Each refresh, off the UI thread: which waiting macOS requests' folders Loomfox can read
    /// now. It only changes their button; nothing closes or starts by itself.
    pub(in crate::shell) fn watch_macos(&mut self, cx: &mut Context<Self>) {
        let waiting: Vec<(PathBuf, u32, PathBuf)> = self
            .companies
            .iter()
            .flat_map(|company| {
                company
                    .home
                    .approvals
                    .iter()
                    .filter(|item| item.status == Status::Pending)
                    .filter_map(|item| blocker_ask(item).filter(|ask| ask.kind == AccessKind::Macos).map(|ask| (company.path.clone(), item.n, PathBuf::from(&ask.target))))
            })
            .collect();
        if waiting.is_empty() {
            if !self.co.macos_ok.is_empty() {
                self.co.macos_ok.clear();
                cx.notify();
            }
            return;
        }
        if self.co.watching_macos || cfg!(feature = "screenshot") {
            return;
        }
        self.co.watching_macos = true;
        let job = cx.background_executor().spawn(async move {
            waiting
                .into_iter()
                .filter(|(_, _, target)| target.is_absolute() && loomfox_core::approval::blocks::macos_lets_in(target))
                .map(|(company, n, _)| (company, n))
                .collect::<std::collections::HashSet<_>>()
        });
        cx.spawn(async move |this, cx| {
            let ok = job.await;
            let _ = this.update(cx, |this, cx| {
                this.co.watching_macos = false;
                if this.co.macos_ok != ok {
                    this.co.macos_ok = ok;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
