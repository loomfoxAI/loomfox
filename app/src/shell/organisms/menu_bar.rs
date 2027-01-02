//! What the menu bar's items do ([`crate::app_menu`] builds the bar). Each handler is
//! registered on the Shell's root only while its item applies, so macOS greys the item out the
//! rest of the time. The menu-only dialogs live here too: About and other notices, Company
//! settings, Pause or Resume all workers, and Keyboard Shortcuts. New Company… opens a page of its
//! own ([`crate::shell::pages::new_company`]).

use std::path::PathBuf;

use gpui::{AnyElement, Context, Div, Entity, FontWeight, Window, div, prelude::*, px};
use loomfox_core::fox;

use crate::shell::templates::companies::Page;
use crate::shell::{CODE_MODE, COMPANIES_MODE, MARKET_MODE, Shell};
use crate::app_menu::{self, *};
use crate::shell::organisms::markdown::MarkdownView;
use crate::tabs::Tab;
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;
use crate::ui::scroll_area::ScrollArea;

const ZOOM_MIN: f32 = crate::ui_state::ZOOMS[0] + 0.01;
const ZOOM_MAX: f32 = crate::ui_state::ZOOMS[crate::ui_state::ZOOMS.len() - 1] - 0.01;
const HELP: &str = include_str!("../../help.md");
const CLI_SKILL: &str = loomfox_core::agent_skill::SOURCE;

#[derive(Default)]
pub(in crate::shell) struct MenuBarUi {
    /// The menu bar as last set, so it is rebuilt only when it changes.
    pub last: Option<MenuState>,
    /// A short message in a dialog: (title, text).
    pub notice: Option<(String, String)>,
    /// A page the notice offers to open (a newer release's), beside OK.
    pub notice_link: Option<String>,
    /// A one-line confirmation that leaves by itself ([`Shell::flash`]): its number, and what it says.
    pub flash: Option<(u64, String)>,
    pub flash_seq: u64,
    /// Check for Updates is asking GitHub.
    pub checking_updates: bool,
    pub shortcuts: bool,
    /// Company settings: monthly budget and alert percentage.
    pub settings: Option<(Entity<TextInput>, Entity<TextInput>)>,
    pub error: Option<String>,
    /// Pause (true) or Resume (false) all workers, waiting for its confirm.
    pub pause_all: Option<bool>,
    /// When the menu bar fox's menu was last filled in, and whether a later fill is waiting.
    pub fox_at: Option<std::time::Instant>,
    pub fox_waiting: bool,
}

/// How long a [`Shell::flash`] stays.
const FLASH_FOR: std::time::Duration = std::time::Duration::from_secs(6);

/// How often at most the menu bar fox's menu is filled in again: often enough to read as live,
/// not on every frame.
const FOX_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// A worker a Pause all can pause: hired, and not paused for another reason.
fn pausable(fox: &crate::data::FoxView) -> bool {
    !fox.pending && fox.paused_reason.is_none()
}

impl Shell {
    /// What the bar shows now.
    fn menu_state(&self, window: &Window, cx: &gpui::App) -> MenuState {
        let view = &self.projects.state.view;
        let recent = view
            .recent
            .iter()
            .filter_map(|folder| {
                let folder = PathBuf::from(folder);
                self.companies
                    .iter()
                    .flat_map(|company| company.projects.iter())
                    .find(|project| project.path == folder)
                    .map(|project| (project.name.clone(), folder))
            })
            .collect();
        let now = loomfox_core::time::now_secs();
        MenuState {
            needs: self.current_company().map(|company| self.all_needs(company, now, cx).len()).unwrap_or(0),
            recent,
            companies: self.companies.iter().map(|company| company.name.clone()).collect(),
            company: self.company,
            globes: self.globes.iter().map(|globe| globe.name.clone()).collect(),
            globe: self.active_globe_ix().unwrap_or(usize::MAX),
            mode: self.mode,
            sidebar: view.sidebar,
            files_panel: view.files_panel,
            status_bar: view.status_bar,
            menu_bar_icon: view.menu_bar_icon,
            full_screen: window.is_fullscreen(),
            tabs: if self.mode == CODE_MODE { self.active_set().map(|set| set.tabs.len()).unwrap_or(0) } else { 0 },
        }
    }

    /// Every menu bar item as last set: (path, action).
    pub fn menu_bar_items(&self) -> Vec<(String, Box<dyn gpui::Action>)> {
        app_menu::items(&app_menu::menus(&self.bar.last.clone().unwrap_or_default()))
    }

    /// Sets the menu bar when what it shows changed; and the UI zoom.
    pub(in crate::shell) fn sync_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = self.projects.state.view.zoom.clamp(crate::ui_state::ZOOMS[0], crate::ui_state::ZOOMS[3]);
        window.set_rem_size(px(16.0 * zoom));
        let state = self.menu_state(window, cx);
        #[cfg(target_os = "macos")]
        self.sync_fox(&state, cx);
        if self.bar.last.as_ref() != Some(&state) {
            cx.set_menus(app_menu::menus(&state));
            self.bar.last = Some(state);
        }
    }

    /// Fills in the menu bar fox's menu while it shows, at most every [`FOX_EVERY`]; a change
    /// sooner than that is filled in when the time is up.
    #[cfg(target_os = "macos")]
    fn sync_fox(&mut self, state: &MenuState, cx: &mut Context<Self>) {
        if !state.menu_bar_icon {
            crate::status_item::sync(None, false);
            return;
        }
        let since = self.bar.fox_at.map(|at| at.elapsed());
        if since.is_some_and(|since| since < FOX_EVERY) {
            if !self.bar.fox_waiting {
                self.bar.fox_waiting = true;
                let wait = FOX_EVERY - since.unwrap_or_default();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.bar.fox_waiting = false;
                        cx.notify();
                    });
                })
                .detach();
            }
            return;
        }
        let menu = self.fox_menu(cx);
        crate::status_item::sync(Some(&menu), true);
        self.bar.fox_at = Some(std::time::Instant::now());
    }

    pub(in crate::shell) fn save_view(&mut self, change: impl FnOnce(&mut crate::ui_state::AppView), cx: &mut Context<Self>) {
        change(&mut self.projects.state.view);
        self.projects.state.save();
        cx.notify();
    }

    /// Saves a new zoom and draws every view again at it, cached ones (Code's terminals, Files)
    /// too: a zoom changes text sizes without always changing their bounds.
    pub(in crate::shell) fn zoom_to(&mut self, change: impl FnOnce(&mut crate::ui_state::AppView), window: &mut Window, cx: &mut Context<Self>) {
        self.save_view(change, cx);
        window.refresh();
    }

    /// File › Open Recent's list: the project of the row just selected goes first.
    pub(in crate::shell) fn note_recent(&mut self) {
        let Some(path) = self.selected.clone() else { return };
        let folder = self.rows().iter().find(|row| row.path == path).and_then(|row| {
            self.current_company().and_then(|company| company.projects.get(row.project)).map(|p| p.path.clone())
        });
        if let Some(folder) = folder
            && self.projects.state.view.note_recent(folder.to_string_lossy().to_string())
        {
            self.projects.state.save();
        }
    }

    /// Whether the mode's own page is drawn: a company to show, and no Settings, New company or
    /// New globe over it.
    pub(in crate::shell) fn mode_page_drawn(&self) -> bool {
        !self.companies.is_empty() && self.new_co.is_none() && self.new_globe.is_none() && !self.agent_settings.open
    }

    /// Whether the sheets that New task, New project and Clone open are drawn where you are:
    /// Companies' page draws them, Code's sidebar does (so only while it shows), Market none.
    pub(in crate::shell) fn sheets_drawn(&self) -> bool {
        self.mode_page_drawn()
            && match self.mode {
                COMPANIES_MODE => true,
                CODE_MODE => self.projects.state.view.sidebar,
                _ => false,
            }
    }

    /// New task in the mode you are in: the selected row's project, else the first one that
    /// can hold tasks; with none, New project first (as + Task does).
    pub(in crate::shell) fn new_task_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = if self.mode == CODE_MODE {
            self.selected_row()
                .map(|row| row.project)
                .or_else(|| self.current_company().and_then(|c| c.code_projects().next().map(|(ix, _)| ix)))
        } else {
            self.new_task_project()
        };
        match project {
            Some(project) => self.open_new_task(project, window, cx),
            None => self.open_new_project(window, cx),
        }
    }

    /// Says a one-line success at the bottom left, over the sidebar's empty foot, for a few seconds:
    /// nothing to close or OK, and clear of every page's own actions.
    pub(in crate::shell) fn flash(&mut self, text: String, cx: &mut Context<Self>) {
        self.bar.flash_seq += 1;
        let seq = self.bar.flash_seq;
        self.bar.flash = Some((seq, text));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLASH_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.bar.flash.as_ref().is_some_and(|(shown, _)| *shown == seq) {
                    this.bar.flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The flash on screen, if there is one.
    pub(in crate::shell) fn flash_toast(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::shell::atoms::glyphs::Glyph;
        // Check for Updates asking GitHub: said here until its answer comes as a notice.
        let (text, glyph) = match self.bar.flash.clone() {
            Some((_, text)) => (text, Glyph::Done),
            None if self.bar.checking_updates => (t!("update.checking").into_owned(), Glyph::Working),
            None => return None,
        };
        let card = crate::shell::pages::onboarding::probed(
            "flash",
            div()
                .id("flash")
                .occlude()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .pr_2()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(crate::tokens::brand::done().opacity(0.3))
                .bg(crate::tokens::brand::panel_raised())
                .text_sm()
                .child(crate::shell::glyph_mark(glyph, 14.0, "flash-mark", theme, cx))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    div()
                        .id("flash-close")
                        .flex_none()
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(|this| this.bg(theme.accent))
                        .child(crate::tokens::icons::icon(crate::tokens::icons::X).size(px(14.0)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bar.flash = None;
                            cx.notify();
                        })),
                ),
        );
        // Beside the company rail and above the Code status bar; notification toasts are at the right.
        let lift = 16.0 + if self.mode == CODE_MODE { 28.0 } else { 0.0 };
        let row = div().absolute().left(px(64.0)).bottom(px(lift)).w(px(236.0)).child(card).child(crate::shell::organisms::design_canvas::covering(self.ds.canvas.clone()));
        Some(gpui::deferred(row).with_priority(3).into_any_element())
    }

    fn notice(&mut self, title: &str, text: String, cx: &mut Context<Self>) {
        self.bar.notice = Some((title.to_string(), text));
        self.bar.notice_link = None;
        cx.notify();
    }

    /// Check for Updates: a newer build already in the bundle offers its relaunch; otherwise the
    /// newest published release is asked for, off the UI thread, and the answer is said as it
    /// is: up to date, a newer release (with its page), or couldn't check.
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if let Some((bundle, started)) = self.updates.watched.clone()
            && let Some(found) = crate::update::check(&bundle, started)
        {
            self.offer_update(Some(found), cx);
            return;
        }
        if self.bar.checking_updates {
            // Already asking: its toast says so; a second ask adds nothing.
            return;
        }
        self.bar.checking_updates = true;
        cx.notify();
        // Screenshot runs don't leave the machine unless pointed at a local releases address.
        let offline = cfg!(feature = "screenshot")
            && std::env::var_os("LOOMFOX_SCREENSHOT").is_some()
            && std::env::var_os("LOOMFOX_RELEASES_URL").is_none();
        let job = cx.background_executor().spawn(async move {
            if offline { crate::update::Published::Unknown("Screenshot runs don't go online.".into()) } else { crate::update::check_published() }
        });
        cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| {
                this.bar.checking_updates = false;
                let (title, text, link) = published_notice(env!("CARGO_PKG_VERSION"), &found);
                this.notice(&title, text, cx);
                this.bar.notice_link = link;
            });
        })
        .detach();
    }

    /// A read-only Markdown tab, or the text in a dialog when no row is selected.
    fn show_doc(&mut self, title: &str, text: String, window: &mut Window, cx: &mut Context<Self>) {
        // A tab only where tabs are: Code, with a row selected. Elsewhere the dialog.
        if self.selected.is_none() || self.mode != CODE_MODE || !self.mode_page_drawn() {
            self.notice(title, text, cx);
            return;
        }
        let mono = self.mono.clone();
        let view = cx.new(|cx| MarkdownView::read_only(title, text, mono, window, cx));
        self.open_view_tab(Tab::Markdown(view), window, cx);
    }

    fn release_notes_text(&self) -> Option<String> {
        if let Some(available) = &self.updates.ready {
            return Some(crate::update::release_notes(available));
        }
        let bundle = crate::update::bundle()?;
        std::fs::read_to_string(bundle.join("Contents/Resources/RELEASE_NOTES.md")).ok()
    }

    fn diagnostics(&self) -> String {
        let macos = loomfox_core::platform::command("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        format!(
            "Loomfox {} (build {})\nmacOS {macos}\nCompanies: {}\nUpdate log: {}",
            env!("CARGO_PKG_VERSION"),
            crate::update::BUILD_ID,
            self.companies.len(),
            crate::update::status_path()
                .map(|status| crate::update::log_path(&status).display().to_string())
                .unwrap_or_else(|| "none".into()),
        )
    }

    fn next_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(set) = self.active_set_mut()
            && set.tabs.len() > 1
        {
            let len = set.tabs.len() as isize;
            set.active = (set.active as isize + by).rem_euclid(len) as usize;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub(in crate::shell) fn open_company_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let budget = self.current_company().and_then(|company| company.home.budget);
        let usd = budget.map(|budget| format!("{}", budget.monthly_usd)).unwrap_or_default();
        let pct = budget.map(|budget| budget.soft_alert_pct).unwrap_or(80).to_string();
        let usd_input = cx.new(|cx| TextInput::new(cx).placeholder("300"));
        let pct_input = cx.new(|cx| TextInput::new(cx).placeholder("80"));
        usd_input.update(cx, |input, cx| input.set_text(usd, window, cx));
        pct_input.update(cx, |input, cx| input.set_text(pct, window, cx));
        let handle = gpui::Focusable::focus_handle(usd_input.read(cx), cx);
        window.focus(&handle, cx);
        self.bar.error = None;
        self.bar.settings = Some((usd_input, pct_input));
        cx.notify();
    }

    fn save_company_settings(&mut self, cx: &mut Context<Self>) {
        let Some((usd, pct)) = self.bar.settings.clone() else { return };
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let usd = usd.read(cx).text().trim().trim_start_matches('$').to_string();
        let pct = pct.read(cx).text().trim().trim_end_matches('%').to_string();
        let result = match (usd.parse::<f64>(), pct.parse::<u64>()) {
            (Ok(usd), Ok(pct)) => loomfox_core::usage::set_company_budget(&company, usd, pct),
            _ => Err("Type the budget in dollars and the alert as a percentage.".into()),
        };
        match result {
            Ok(()) => {
                self.bar.settings = None;
                self.reload(cx);
            },
            Err(error) => self.bar.error = Some(error),
        }
        cx.notify();
    }

    /// Pause all: every hired worker not already paused gets `paused_reason = "manual"` and its
    /// agents stopped. Resume all clears only those manual pauses; a budget's stays.
    fn pause_all(&mut self, pause: bool, cx: &mut Context<Self>) {
        let Some(company) = self.current_company().cloned() else { return };
        let mut errors = Vec::new();
        for worker in &company.profiles {
            let manual = worker.paused_reason.as_deref() == Some("manual");
            if pause && pausable(worker) {
                match fox::set_paused_reason(&company.path, &worker.id, Some("manual")) {
                    Ok(()) => self.set_worker_paused(&worker.id, true, cx),
                    Err(error) => errors.push(format!("{}: {error}", worker.name)),
                }
            } else if !pause && manual {
                if loomfox_core::usage::launch_refusal(&company.path, &worker.id).is_some() {
                    continue;
                }
                match fox::set_paused_reason(&company.path, &worker.id, None) {
                    Ok(()) => self.set_worker_paused(&worker.id, false, cx),
                    Err(error) => errors.push(format!("{}: {error}", worker.name)),
                }
            }
        }
        self.co.error = (!errors.is_empty()).then(|| errors.join("; "));
        self.reload(cx);
    }

    /// The root's menu handlers, each only while its item applies.
    pub(in crate::shell) fn menu_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        let company = self.current_company();
        let has_company = company.is_some();
        let here = self.mode_page_drawn() && self.mode != MARKET_MODE;
        let sheets = self.sheets_drawn();
        let can_pause = company.is_some_and(|company| company.profiles.iter().any(pausable));
        let can_resume = company
            .is_some_and(|company| company.profiles.iter().any(|fox| fox.paused_reason.as_deref() == Some("manual")));
        let tabs = self.mode == CODE_MODE && self.active_set().is_some_and(|set| set.tabs.len() > 1);
        let notes = self.updates.ready.is_some()
            || crate::update::bundle().is_some_and(|b| b.join("Contents/Resources/RELEASE_NOTES.md").exists());
        let switch = self.companies.len() > 1;
        let zoom = self.projects.state.view.zoom;
        root.on_action(cx.listener(|this, _: &About, _, cx| {
            let text = format!(
                "Version {} (build {}).\n\nCompanies, code and agents in one app.",
                env!("CARGO_PKG_VERSION"),
                crate::update::BUILD_ID
            );
            this.notice("Loomfox", text, cx);
        }))
        .on_action(cx.listener(|this, _: &CheckForUpdates, _, cx| this.check_for_updates(cx)))
        // Settings opens over the mode you are in and Back to app returns there: only the top
        // bar changes the mode.
        .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_agent_settings(cx)))
        .on_action(cx.listener(|this, _: &SetUpLoomfox, window, cx| this.open_setup(0, window, cx)))
        .on_action(cx.listener(|this, _: &InstallCommand, _, cx| {
            this.open_agent_settings(cx);
            this.onboarding.settings_page = true;
        }))
        .on_action(cx.listener(|_, _: &HideApp, _, cx| cx.hide()))
        .on_action(cx.listener(|_, _: &HideOthers, _, cx| cx.hide_other_apps()))
        .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
            if !this.bot_blocks(crate::shell::pages::bot_edit::Leave::Quit, cx) {
                cx.quit();
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleMenuBarIcon, _, cx| {
            this.save_view(|view| view.menu_bar_icon = !view.menu_bar_icon, cx)
        }))
        // Each item works in the mode you are in, or is greyed out there: only the top bar
        // changes the mode. New task, New project and Clone open sheets the mode's page draws.
        .when(has_company && sheets, |root| {
            root.on_action(cx.listener(|this, _: &NewTask, window, cx| this.new_task_here(window, cx)))
                .on_action(cx.listener(|this, _: &NewProject, window, cx| this.open_new_project(window, cx)))
                .on_action(cx.listener(|this, _: &CloneRepo, window, cx| {
                    if this.mode == COMPANIES_MODE {
                        this.open_clone_sheet(window, cx);
                    } else {
                        this.open_clone_github(None, window, cx);
                    }
                }))
        })
        .when(has_company && here, |root| {
            // Companies adds the folder where you are (the Projects "+" menu's way); Code adds
            // it and selects it there.
            root.on_action(cx.listener(|this, _: &AddFolder, window, cx| {
                if this.mode == COMPANIES_MODE {
                    this.open_folder_here(window, cx);
                } else {
                    this.browse_for_project(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.open_folder_here(window, cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                if this.company_find_applies() {
                    this.open_company_find(window, cx);
                } else {
                    this.open_menu(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.find(false, window, cx)))
            .on_action(cx.listener(|this, _: &FindInFiles, window, cx| this.find(true, window, cx)))
            .on_action(cx.listener(|this, action: &OpenRecent, window, cx| this.open_recent(&action.path, window, cx)))
        })
        .when(has_company && here && self.mode == COMPANIES_MODE, |root| {
            root.on_action(cx.listener(|this, _: &NeedsYou, _, cx| this.company_page(Page::Inbox, cx)))
                .on_action(cx.listener(|this, _: &CompanyHome, _, cx| this.company_page(Page::Home, cx)))
                .on_action(cx.listener(|this, _: &OrgChart, _, cx| this.company_page(Page::Org, cx)))
                .on_action(cx.listener(|this, _: &Spend, _, cx| this.company_page(Page::Spend, cx)))
        })
        .when(has_company, |root| {
            // Hire opens over whatever page you're on.
            root.on_action(cx.listener(|this, _: &NewWorker, window, cx| this.open_new_fox(window, cx)))
                .on_action(cx.listener(|this, _: &ToggleFilesPanel, _, cx| {
                    this.save_view(|view| view.files_panel = !view.files_panel, cx)
                }))
                .on_action(cx.listener(|this, _: &CompanySettings, window, cx| this.open_company_settings(window, cx)))
        })
        .on_action(cx.listener(|this, _: &NewCompany, window, cx| this.open_new_company(window, cx)))
        .on_action(cx.listener(|this, _: &NewGlobe, window, cx| this.open_new_globe(window, cx)))
        .on_action(cx.listener(|this, _: &FindCompany, window, cx| this.open_company_search(window, cx)))
        .on_action(cx.listener(|this, _: &ShowGlobesInFinder, _, cx| this.show_globes_in_finder(cx)))
        .on_action(cx.listener(|this, action: &SwitchGlobe, window, cx| this.switch_globe_at(action.ix, window, cx)))
        // Closing the window hides Loomfox: every tab's program keeps running, as after ⌘Q, and
        // clicking the Dock icon shows the same window again.
        .on_action(cx.listener(|this, _: &crate::shell::SaveBot, _, cx| {
            this.save_bot_key(cx);
        }))
        .on_action(cx.listener(|this, _: &CloseWindow, _, cx| {
            if this.may_hide(cx) {
                cx.hide();
            }
        }))
        .on_action(cx.listener(|this, _: &ShowCompanies, window, cx| this.set_mode(COMPANIES_MODE, window, cx)))
        .on_action(cx.listener(|this, _: &ShowCode, window, cx| this.set_mode(CODE_MODE, window, cx)))
        .on_action(cx.listener(|this, _: &ShowMarket, window, cx| this.set_mode(MARKET_MODE, window, cx)))
        .on_action(
            cx.listener(|this, _: &ToggleSidebar, _, cx| this.save_view(|view| view.sidebar = !view.sidebar, cx)),
        )
        .on_action(
            cx.listener(|this, _: &ToggleStatusBar, _, cx| {
                this.save_view(|view| view.status_bar = !view.status_bar, cx)
            }),
        )
        .when(zoom < ZOOM_MAX, |root| {
            root.on_action(
                cx.listener(|this, _: &ZoomIn, window, cx| this.zoom_to(|view| view.zoom = view.zoom_step(1), window, cx)),
            )
        })
        .when(zoom > ZOOM_MIN, |root| {
            root.on_action(
                cx.listener(|this, _: &ZoomOut, window, cx| this.zoom_to(|view| view.zoom = view.zoom_step(-1), window, cx)),
            )
        })
        .when((zoom - 1.0).abs() > 0.01, |root| {
            root.on_action(cx.listener(|this, _: &ActualSize, window, cx| this.zoom_to(|view| view.zoom = 1.0, window, cx)))
        })
        .on_action(cx.listener(|_, _: &ToggleFullScreen, window, _| window.toggle_fullscreen()))
        .when(can_pause, |root| {
            root.on_action(cx.listener(|this, _: &PauseAllWorkers, _, cx| {
                this.bar.pause_all = Some(true);
                cx.notify();
            }))
        })
        .when(can_resume, |root| {
            root.on_action(cx.listener(|this, _: &ResumeAllWorkers, _, cx| {
                this.bar.pause_all = Some(false);
                cx.notify();
            }))
        })
        .when(switch, |root| {
            root.on_action(cx.listener(|this, action: &SwitchCompany, window, cx| {
                if action.ix < this.companies.len() {
                    this.select_company(action.ix, window, cx);
                }
            }))
        })
        .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
        .on_action(cx.listener(|_, _: &ZoomWindow, window, _| window.zoom_window()))
        .when(tabs, |root| {
            root.on_action(cx.listener(|this, _: &NextTab, window, cx| this.next_tab(1, window, cx)))
                .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.next_tab(-1, window, cx)))
        })
        .on_action(cx.listener(|_, _: &BringAllToFront, _, cx| cx.activate(true)))
        .on_action(
            cx.listener(|this, _: &Help, window, cx| this.show_doc("Loomfox Help", HELP.to_string(), window, cx)),
        )
        .on_action(cx.listener(|this, _: &KeyboardShortcuts, _, cx| {
            this.bar.shortcuts = true;
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &CliHelp, window, cx| {
            // Without the skill's front matter.
            let text = CLI_SKILL.splitn(3, "\n---\n").last().unwrap_or(CLI_SKILL).to_string();
            this.show_doc("Using the loomfox CLI", text, window, cx);
        }))
        .when(notes, |root| {
            root.on_action(cx.listener(|this, _: &ReleaseNotes, window, cx| {
                if let Some(text) = this.release_notes_text() {
                    this.show_doc("Release notes", text, window, cx);
                }
            }))
        })
        .on_action(cx.listener(|this, _: &ReportProblem, _, cx| {
            let text = this.diagnostics();
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            this.notice(
                "Report a problem",
                format!(
                    "These details are on your clipboard. Paste them into your report with what you did and \
                     what happened.\n\n{text}"
                ),
                cx,
            );
        }))
    }

    /// The top bar's Companies / Code / Market, and the View menu's items: the only way the
    /// mode changes by choice. Settings is closed (it shows over any mode, so it would stay).
    pub(in crate::shell) fn set_mode(&mut self, mode: usize, window: &mut Window, cx: &mut Context<Self>) {
        if mode != self.mode && self.bot_blocks(crate::shell::pages::bot_edit::Leave::Mode(mode), cx) {
            return;
        }
        if self.agent_settings.open && mode != self.mode {
            self.close_settings(cx);
        }
        if mode != self.mode {
            self.reset_bot_card(cx);
        }
        self.mode = mode;
        self.close_notices(cx);
        if mode == CODE_MODE {
            self.focus_active(window, cx);
        }
        self.load_page_data(cx);
        cx.notify();
    }

    /// Writes where you are (the mode, the company, its page, Code's selected row), so the next
    /// launch opens there. Called while drawing: every way to a place is a user's, since nothing
    /// at launch moves you.
    pub(in crate::shell) fn save_last_place(&mut self) {
        let mode = match self.mode {
            COMPANIES_MODE => "companies",
            CODE_MODE => "code",
            _ => return,
        };
        let company = self.current_company().map(|company| company.path.to_string_lossy().into_owned());
        let page = match (&self.co.page, &self.tp.target) {
            (Page::Task, Some((project, key))) => Some(format!("task:{project}|{key}")),
            (page, _) => page.key(),
        };
        let row = self.selected.as_ref().map(|row| row.to_string_lossy().into_owned());
        let view = &self.projects.state.view;
        let unchanged = view.last_mode.as_deref() == Some(mode)
            && view.last_company == company
            && view.last_page == page
            && view.last_row == row;
        if !unchanged {
            let view = &mut self.projects.state.view;
            view.last_mode = Some(mode.into());
            view.last_company = company;
            view.last_page = page;
            view.last_row = row;
            self.projects.state.save();
        }
    }

    /// Puts you back where the last run left you: the company, its page (Home if that is
    /// gone), and Code's row. Only at launch, before anything is drawn.
    pub(in crate::shell) fn restore_last_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.projects.state.view.clone();
        let Some(ix) = view
            .last_company
            .as_deref()
            .and_then(|saved| self.companies.iter().position(|company| company.path.to_string_lossy() == saved))
        else {
            return;
        };
        if ix != self.company {
            self.select_company(ix, window, cx);
        }
        if let Some(row) = view.last_row.as_deref().map(std::path::PathBuf::from)
            && self.rows().iter().any(|candidate| candidate.path == row)
        {
            self.select_worktree(Some(row), window, cx);
        }
        let Some(saved) = view.last_page.as_deref() else { return };
        if let Some((project, key)) = saved.strip_prefix("task:").and_then(|rest| rest.split_once('|')) {
            let found = self.current_company().is_some_and(|company| {
                company.task_rows().any(|row| {
                    row.task.as_ref().is_some_and(|task| task.key == key)
                        && company.projects.get(row.project).is_some_and(|p| p.id == project)
                })
            });
            if found {
                self.open_task_page(project, key, window, cx);
            }
            return;
        }
        if let Some(company) = self.current_company() {
            let page = Page::from_key(saved, company);
            self.go(page, cx);
        }
    }

    /// A Companies page of the company shown. The Company menu's items, only in Companies mode.
    pub(in crate::shell) fn company_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.go(page, cx);
    }

    /// Find (and Find in Files): Code searches the files panel; Companies opens its own search
    /// (⌘K's), on Files for Find in Files.
    fn find(&mut self, contents: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != CODE_MODE {
            self.open_company_find(window, cx);
            if contents {
                self.company_find.filter = crate::shell::organisms::company_find::Filter::Files;
            }
            return;
        }
        self.right_tab = 0;
        self.save_view(|view| view.files_panel = true, cx);
        self.files.update(cx, |files, cx| files.search(contents, window, cx));
    }

    fn open_recent(&mut self, folder: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.companies.iter().enumerate().find_map(|(ix, company)| {
            let project = company.projects.iter().position(|project| project.path == folder)?;
            let row = company.rows.iter().find(|row| row.project == project && row.task.is_none());
            Some((ix, row.map(|row| row.path.clone())))
        });
        let Some((company, row)) = found else {
            self.notice("Project not found", format!("{} isn't a project anymore.", folder.display()), cx);
            return;
        };
        if company != self.company {
            self.select_company(company, window, cx);
        }
        // Companies opens the project's page; Code selects its row.
        if self.mode == COMPANIES_MODE {
            let id = self.current_company().and_then(|c| c.projects.iter().find(|p| p.path == folder)).map(|p| p.id.clone());
            if let Some(id) = id {
                self.open_project_page(&id, cx);
            }
        } else if let Some(row) = row {
            self.select_worktree(Some(row), window, cx);
        }
        cx.notify();
    }

    /// The menu bar's dialogs.
    pub(in crate::shell) fn menu_dialogs(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            self.notice_dialog(theme, cx),
            self.shortcuts_dialog(theme, window, cx),
            self.company_settings_dialog(theme, cx),
            self.pause_all_dialog(theme, cx),
        ]
    }

    fn notice_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (title, text) = self.bar.notice.clone().unwrap_or_default();
        let close = cx.listener(|this, _, _, cx| {
            this.bar.notice = None;
            cx.notify();
        });
        Dialog::new("menu-notice", self.bar.notice.is_some())
            .width(px(520.0))
            .title(title)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.bar.notice = None;
                    cx.notify();
                }
            }))
            .child(
                div().max_h(px(420.0)).child(
                    ScrollArea::new("menu-notice-scroll")
                        .child(div().text_sm().text_color(theme.muted_foreground).whitespace_normal().child(text)),
                ),
            )
            .footer(
                div()
                    .flex()
                    .gap_2()
                    .children(self.bar.notice_link.clone().map(|url| {
                        crate::shell::pages::onboarding::probed(
                            "notice-link",
                            Button::new("notice-link", "Open release page")
                                .variant(ButtonVariant::Outline)
                                .on_click(cx.listener(move |this, _, _, cx| this.open_in_browser(&url, cx))),
                        )
                    }))
                    .child(crate::shell::pages::onboarding::probed("notice-ok", Button::new("notice-ok", "OK").on_click(close))),
            )
            .into_any_element()
    }

    fn shortcuts_dialog(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Every item, whether or not it applies now.
        let state = MenuState { tabs: 9, ..self.bar.last.clone().unwrap_or_default() };
        let menus = app_menu::menus(&state);
        let line = |name: String, key: String| {
            div()
                .flex()
                .justify_between()
                .gap_4()
                .py_0p5()
                .child(div().text_sm().child(name))
                .child(div().text_sm().text_color(theme.muted_foreground).child(key))
        };
        let elsewhere = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .w(px(230.0))
            .child(
                div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child("Elsewhere"),
            )
            .children(
                app_menu::ELSEWHERE.iter().map(|(name, keys)| line(name.to_string(), app_menu::shortcut_text(keys))),
            );
        let columns = menus.iter().map(|menu| {
            let rows = app_menu::items(std::slice::from_ref(menu)).into_iter().filter_map(|(path, action)| {
                let key = window.bindings_for_action(action.as_ref()).first().map(|binding| {
                    binding
                        .keystrokes()
                        .iter()
                        .map(|k| app_menu::shortcut_text(&k.unparse(gpui::OperatingSystem::Mac)))
                        .collect::<String>()
                })?;
                let name = path.rsplit(" › ").next().unwrap_or_default().to_string();
                Some(line(name, key))
            });
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .w(px(230.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(menu.name.clone()),
                )
                .children(rows)
        });
        let terminal = div().text_xs().text_color(theme.muted_foreground).child(
            "In a terminal, ⌘C copies the selection and ⌘V pastes; ⌃⇥ switches tabs instead of reaching the program.",
        );
        Dialog::new("shortcuts", self.bar.shortcuts)
            .width(px(780.0))
            .title("Keyboard Shortcuts")
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.bar.shortcuts = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().flex().flex_wrap().gap_x_6().gap_y_4().children(columns).child(elsewhere))
                    .child(terminal),
            )
            .into_any_element()
    }

    fn company_settings_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
        let field = |label: &'static str, input: Option<Entity<TextInput>>| {
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
                .children(input)
        };
        let (usd, pct) = self.bar.settings.clone().unzip();
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("cs-footer-", &bounds))
            .child(Button::new("cs-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.bar.settings = None;
                    cx.notify();
                },
            )))
            .child(
                Button::new("cs-save", "Save").on_click(cx.listener(|this, _, _, cx| this.save_company_settings(cx))),
            );
        Dialog::new("company-settings", self.bar.settings.is_some())
            .width(px(440.0))
            .title(format!("{name} settings"))
            .description("The company's monthly budget, in API-equivalent dollars, and when Home warns you.")
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.bar.settings = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(field("Monthly budget ($)", usd))
                    .child(field("Warn at (% of the budget)", pct)),
            )
            .when_some(self.bar.error.clone().filter(|_| self.bar.settings.is_some()), |this, error| {
                this.child(div().text_xs().text_color(theme.destructive).child(error))
            })
            .footer(footer)
            .into_any_element()
    }

    fn pause_all_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let pause = self.bar.pause_all.unwrap_or(true);
        let company = self.current_company();
        let names: Vec<String> = company
            .map(|company| {
                company
                    .profiles
                    .iter()
                    .filter(|fox| if pause { pausable(fox) } else { fox.paused_reason.as_deref() == Some("manual") })
                    .map(|fox| fox.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let text = if pause {
            format!(
                "{} stop where they are: their sessions pause and they can't be started until you resume \
                 them.",
                crate::shell::templates::companies::and_list(&names)
            )
        } else {
            format!(
                "{} pick up where they stopped. Bots paused at their budget stay paused.",
                crate::shell::templates::companies::and_list(&names)
            )
        };
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("pause-all-footer-", &bounds))
            .child(Button::new("pause-all-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.bar.pause_all = None;
                    cx.notify();
                },
            )))
            .child(
                Button::new("pause-all-confirm", if pause { "Pause all" } else { "Resume all" })
                    .variant(if pause { ButtonVariant::Destructive } else { ButtonVariant::Default })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.bar.pause_all = None;
                        this.pause_all(pause, cx);
                    })),
            );
        Dialog::new("pause-all", self.bar.pause_all.is_some())
            .width(px(460.0))
            .title(if pause { "Pause all bots?" } else { "Resume all bots?" })
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.bar.pause_all = None;
                    cx.notify();
                }
            }))
            .child(div().text_sm().text_color(theme.muted_foreground).child(text))
            .footer(footer)
            .into_any_element()
    }
}

/// Check for Updates' answer as a notice: (title, text, page to open).
fn published_notice(running: &str, found: &crate::update::Published) -> (String, String, Option<String>) {
    use crate::update::Published;
    match found {
        Published::UpToDate { latest } if latest == running => {
            ("Loomfox is up to date".into(), format!("Loomfox {running} is the newest release."), None)
        },
        Published::UpToDate { latest } => (
            "Loomfox is up to date".into(),
            format!("This build ({running}) is newer than the newest release ({latest})."),
            None,
        ),
        Published::Available { version, url } => (
            format!("Loomfox {version} is available"),
            format!("You have {running}. The release page has the download and what changed."),
            Some(url.clone()),
        ),
        Published::Unknown(why) => (
            "Couldn't check for updates".into(),
            format!("Loomfox couldn't read the newest release from GitHub ({why}). Check your connection and try again."),
            None,
        ),
    }
}

#[cfg(test)]
mod update_notice_tests {
    use super::published_notice;
    use crate::update::Published;

    #[test]
    fn check_for_updates_says_each_answer_honestly() {
        let (title, _, link) = published_notice("0.1.3", &Published::UpToDate { latest: "0.1.3".into() });
        assert_eq!((title.as_str(), link), ("Loomfox is up to date", None));
        let (_, text, _) = published_notice("0.2.0", &Published::UpToDate { latest: "0.1.3".into() });
        assert!(text.contains("newer than the newest release (0.1.3)"), "{text}");
        let url = "https://github.com/loomfoxAI/loomfox/releases/tag/v0.2.0".to_string();
        let (title, _, link) = published_notice("0.1.3", &Published::Available { version: "0.2.0".into(), url: url.clone() });
        assert_eq!((title.as_str(), link), ("Loomfox 0.2.0 is available", Some(url)));
        let (title, text, link) = published_notice("0.1.3", &Published::Unknown("Could not resolve host".into()));
        assert_eq!((title.as_str(), link), ("Couldn't check for updates", None));
        assert!(!text.contains("up to date"), "{text}");
    }
}

/// Settings opens over the mode you are in, and Back to app returns there: only the top bar
/// switches between Companies and Code.
#[cfg(test)]
mod settings_mode_tests {
    use crate::app_menu::OpenSettings;
    use crate::shell::{CODE_MODE, COMPANIES_MODE, Shell};
    use gpui::TestAppContext;

    fn root() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/opn");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
        (dir, root)
    }

    #[gpui::test]
    fn settings_keeps_the_mode_it_was_opened_from(cx: &mut TestAppContext) {
        let (_dir, root) = root();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        for mode in [COMPANIES_MODE, CODE_MODE] {
            shell.update_in(cx, |shell, window, cx| shell.set_mode(mode, window, cx));
            cx.run_until_parked();
            // Cmd+, (and the menu's Settings…): Settings shows, the mode stays.
            cx.dispatch_action(OpenSettings);
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| (shell.agent_settings.open, shell.mode)), (true, mode));
            // Back to app: where you were.
            shell.update_in(cx, |shell, _, cx| shell.close_settings(cx));
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| (shell.agent_settings.open, shell.mode)), (false, mode));
        }
    }

    /// What each sheet-opening menu item left open: New task (with no project, New project),
    /// New project, the clone sheets, search, the + menu and Hire.
    fn opened(shell: &Shell) -> [bool; 6] {
        [
            shell.tasks.new_task.open,
            shell.tasks.new_project.open,
            shell.projects.add.clone_open || shell.projects.clone.open,
            shell.company_find.open,
            shell.menu.open,
            shell.new_fox.open,
        ]
    }

    fn reset(shell: &mut Shell) {
        shell.tasks.new_task.open = false;
        shell.tasks.new_project.open = false;
        shell.projects.add.clone_open = false;
        shell.projects.clone.open = false;
        shell.company_find.open = false;
        shell.menu.open = false;
        shell.new_fox.open = false;
        shell.hire.onboard.step = None;
    }

    /// The File, Edit and Company menus' items (and their shortcuts) do their job in the mode
    /// you are in, or are greyed out there; none of them changes the mode.
    #[gpui::test]
    fn menu_items_keep_the_mode(cx: &mut TestAppContext) {
        use crate::app_menu::*;
        use crate::shell::MARKET_MODE;
        use crate::shell::templates::companies::Page;
        let (_dir, root) = root();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        let none = [false; 6];
        let cases: Vec<(usize, Box<dyn gpui::Action>, [bool; 6])> = vec![
            // Companies: its own New task (New project first, with no project), clone sheet and search.
            (COMPANIES_MODE, Box::new(NewTask), [false, true, false, false, false, false]),
            (COMPANIES_MODE, Box::new(NewProject), [false, true, false, false, false, false]),
            (COMPANIES_MODE, Box::new(CloneRepo), [false, false, true, false, false, false]),
            (COMPANIES_MODE, Box::new(AddFolder), none),
            (COMPANIES_MODE, Box::new(OpenFolder), none),
            (COMPANIES_MODE, Box::new(NewWorker), [false, false, false, false, false, true]),
            (COMPANIES_MODE, Box::new(Search), [false, false, false, true, false, false]),
            (COMPANIES_MODE, Box::new(Find), [false, false, false, true, false, false]),
            (COMPANIES_MODE, Box::new(FindInFiles), [false, false, false, true, false, false]),
            // Code: its own sheets, + menu and files search.
            (CODE_MODE, Box::new(NewTask), [false, true, false, false, false, false]),
            (CODE_MODE, Box::new(NewProject), [false, true, false, false, false, false]),
            (CODE_MODE, Box::new(AddFolder), none),
            (CODE_MODE, Box::new(OpenFolder), none),
            (CODE_MODE, Box::new(NewWorker), [false, false, false, false, false, true]),
            (CODE_MODE, Box::new(Search), [false, false, false, false, true, false]),
            (CODE_MODE, Box::new(Find), none),
            // The Company menu's pages are Companies' own: greyed out in Code.
            (CODE_MODE, Box::new(CompanyHome), none),
            (CODE_MODE, Box::new(NeedsYou), none),
            // Market draws none of these sheets: the items are greyed out, Hire still opens.
            (MARKET_MODE, Box::new(NewTask), none),
            (MARKET_MODE, Box::new(NewProject), none),
            (MARKET_MODE, Box::new(CloneRepo), none),
            (MARKET_MODE, Box::new(AddFolder), none),
            (MARKET_MODE, Box::new(OpenFolder), none),
            (MARKET_MODE, Box::new(Search), none),
            (MARKET_MODE, Box::new(Find), none),
            (MARKET_MODE, Box::new(OrgChart), none),
            (MARKET_MODE, Box::new(NewWorker), [false, false, false, false, false, true]),
        ];
        for (mode, action, want) in cases {
            let name = action.name();
            shell.update_in(cx, |shell, window, cx| {
                reset(shell);
                // As closing a sheet leaves it: the window's root focused.
                window.focus(&shell.root_focus, cx);
                shell.set_mode(mode, window, cx);
            });
            cx.run_until_parked();
            shell.update_in(cx, |_, window, cx| window.dispatch_action(action.boxed_clone(), cx));
            cx.run_until_parked();
            let (now, got) = shell.read_with(cx, |shell, _| (shell.mode, opened(shell)));
            assert_eq!(now, mode, "{name} changed the mode");
            assert_eq!(got, want, "{name} in mode {mode}");
        }
        // Company › Home in Companies opens it there.
        shell.update_in(cx, |shell, window, cx| {
            reset(shell);
            window.focus(&shell.root_focus, cx);
            shell.set_mode(COMPANIES_MODE, window, cx);
            shell.go(Page::Org, cx);
        });
        cx.run_until_parked();
        shell.update_in(cx, |_, window, cx| window.dispatch_action(Box::new(CompanyHome), cx));
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |shell, _| (shell.mode, shell.co.page.clone())), (COMPANIES_MODE, Page::Home));
    }

    /// Nothing inside the app jumps between modes: ⌘K's results, New company's clone and New
    /// globe's Open a code project each do their job in the mode you are in.
    #[gpui::test]
    fn in_app_actions_keep_the_mode(cx: &mut TestAppContext) {
        use crate::shell::MARKET_MODE;
        use crate::shell::organisms::company_find::FindRow;
        use crate::shell::organisms::tasks::SourceChoice;
        let (_dir, root) = root();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));

        // ⌘K, then ⌘↵ on a result: it opens in Companies, as ↵ does (there is no Open in Code).
        let want = shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(COMPANIES_MODE, window, cx);
            shell.open_company_find(window, cx);
            match shell.company_find_rows(cx).into_iter().next() {
                Some(FindRow::Page(page)) => page.page,
                other => panic!("an empty search lists the pages first, got {other:?}"),
            }
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-enter");
        cx.run_until_parked();
        let (mode, open, page) = shell.read_with(cx, |shell, _| (shell.mode, shell.company_find.open, shell.co.page.clone()));
        assert_eq!((mode, open), (COMPANIES_MODE, false), "⌘↵ opens the result where you are");
        assert_eq!(page, want);

        // New company with a clone URL: the Clone sheet, filled in, over the company's Home.
        let url = "https://github.com/acme/site.git";
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(COMPANIES_MODE, window, cx);
            shell.open_new_company(window, cx);
            let made = loomfox_core::company_new::Made { dir: shell.companies[0].path.clone(), goal: None, ceo: None };
            shell.new_company_made(made, Default::default(), Some(url.into()), window, cx);
        });
        cx.run_until_parked();
        let (mode, form) = shell.read_with(cx, |shell, cx| {
            let form = &shell.tasks.new_project;
            (shell.mode, (form.open, form.source == SourceChoice::Clone, form.url.read(cx).text().to_string()))
        });
        assert_eq!(mode, COMPANIES_MODE, "New company's clone changed the mode");
        assert_eq!(form, (true, true, url.to_string()));

        // New globe › Open a code project adds the folder where you are, in every mode.
        for mode in [COMPANIES_MODE, CODE_MODE, MARKET_MODE] {
            shell.update_in(cx, |shell, window, cx| {
                shell.tasks.new_project.open = false;
                shell.set_mode(mode, window, cx);
                shell.new_globe_open_project(window, cx);
            });
            cx.run_until_parked();
            assert_eq!(shell.read_with(cx, |shell, _| shell.mode), mode, "Open a code project changed the mode");
        }
    }

    /// Take over on a browser approval answers it where you are: only Code opens the bot's tab,
    /// and nothing in it sets the mode. (A bot's browser page can't be made offscreen, so this
    /// reads the source.)
    #[test]
    fn take_over_keeps_the_mode() {
        let source = include_str!("browser_bridge.rs");
        let body = source.split("fn take_over_in(").nth(1).unwrap().split("\n    }\n").next().unwrap();
        assert!(!body.contains("set_mode("), "Take over must not change the mode");
        assert!(!body.contains(".mode = "), "Take over must not change the mode");
        assert!(body.contains("if self.mode == crate::shell::CODE_MODE"), "only Code opens the tab");
    }
}
