//! The window: top bar with the mode switcher, then (in Code mode) the company rail, the
//! sidebar of projects and their foxes, the fox header and session tabs with their terminal,
//! the right panel, and the footer.
//!
//! Each row is You (the project's `repo/`) or a fox's own folder on the project (see `data`).
//! They are reloaded off the UI thread every few seconds, when the window comes to the front,
//! when a tab's process exits and after a fox gets a folder. Tab sets are keyed by folder, so
//! they survive reloads. In code, a row is still called a worktree: that is what git calls it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) mod atoms;
mod live;
mod loads;
pub(crate) use organisms::storage::live_session_files;
mod molecules;
pub(crate) mod organisms;
mod pages;
mod templates;

use molecules::foxes::NewFoxForm;
use organisms::menu::{AgentSettings, Agents, Menu};
use templates::code_mode::empty_state;

use gpui::{AnyElement, App, Bounds, Context, Div, Hsla, Pixels, SharedString, Subscription, Window, div, point, prelude::*, px, svg};

use crate::ui::motion;
use loomfox_agents::SessionStatus;
use loomfox_agents::session::SessionFile;
use loomfox_core::git::GitStatus;

use crate::data::{self, CompanyView, ProjectView, WorktreeRow};
use crate::shell::organisms::browser::BrowserView;
use crate::shell::organisms::markdown::MarkdownView;
use crate::shell::organisms::simulator::SimulatorView;
use crate::shell::organisms::terminal_view::{Exited, Launch, Record, TerminalView};
use crate::shell::organisms::viewer::FileViewer;
use crate::tabs::{Mark, OpenTab, Tab};
use crate::tokens::brand;
use crate::tokens::fonts;
use crate::tokens::icons::{
    CIRCLE_CHECK, DIAMOND, FILE_CODE, FILE_TEXT, GLOBE, LOADER_CIRCLE, SMARTPHONE, SQUARE_TERMINAL, icon,
};
use crate::tokens::theme::{ActiveTheme, Theme};
use crate::ui::input::{InputEvent, TextInput};

gpui::actions!(
    loomfox,
    [
        /// ⌘T: a terminal in the selected worktree.
        NewTerminal,
        /// ⌘⌥T: the agent last started from the + menu (Claude Code at first).
        StartLastAgent,
        /// ⌘W: close the current tab.
        CloseTab,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateTab9,
        /// ⌘S on a bot's page: saves its unsaved changes.
        SaveBot,
    ]
);

/// The app's shortcuts. The terminal passes ⌘-keys it doesn't use on, so these reach the shell.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("cmd-t", NewTerminal, None),
        gpui::KeyBinding::new("cmd-s", crate::shell::organisms::markdown::Save, Some("Markdown")),
        // Anywhere on a bot's page, focused field or not; a markdown file's own ⌘S wins inside it.
        gpui::KeyBinding::new("cmd-s", SaveBot, None),
        gpui::KeyBinding::new("cmd-alt-t", StartLastAgent, None),
        gpui::KeyBinding::new("cmd-w", CloseTab, None),
        gpui::KeyBinding::new("cmd-1", ActivateTab1, None),
        gpui::KeyBinding::new("cmd-2", ActivateTab2, None),
        gpui::KeyBinding::new("cmd-3", ActivateTab3, None),
        gpui::KeyBinding::new("cmd-4", ActivateTab4, None),
        gpui::KeyBinding::new("cmd-5", ActivateTab5, None),
        gpui::KeyBinding::new("cmd-6", ActivateTab6, None),
        gpui::KeyBinding::new("cmd-7", ActivateTab7, None),
        gpui::KeyBinding::new("cmd-8", ActivateTab8, None),
        gpui::KeyBinding::new("cmd-9", ActivateTab9, None),
    ]);
}

/// The top nav's modes, by their words' keys (`nav.*` in locales/).
const MODES: [&str; 3] = ["nav.companies", "nav.code", "nav.market"];
const COMPANIES_MODE: usize = 0;
const CODE_MODE: usize = 1;

/// The mode Loomfox opens in: the one you were last in; before there is one (the first launch
/// after setup), the path picked at setup; else Code. Nothing else decides it.
fn launch_mode(last: Option<&str>, path: Option<pages::onboarding::SetupPath>) -> usize {
    match last {
        Some("companies") => COMPANIES_MODE,
        Some("code") => CODE_MODE,
        _ => path.map_or(CODE_MODE, |path| path.mode()),
    }
}
const MARKET_MODE: usize = 2;
const RAIL: f32 = 72.0;
/// Where macOS draws the window's close, minimise and zoom buttons over the app (its title bar
/// is transparent). The top bar leaves that corner empty; anything else drawn at the window's
/// top edge (a flow over the whole window) starts its content at [`WINDOW_BUTTONS_END`] or
/// below the buttons.
pub(crate) const WINDOW_BUTTONS_AT: f32 = 14.0;
/// Where the window's buttons end, with room after them.
#[cfg(target_os = "macos")]
pub(crate) const WINDOW_BUTTONS_END: f32 = 88.0;
/// No buttons over the app here: the usual edge inset.
#[cfg(not(target_os = "macos"))]
pub(crate) const WINDOW_BUTTONS_END: f32 = 24.0;
const SIDEBAR: f32 = 260.0;
pub(in crate::shell) const RIGHT_PANEL: f32 = 300.0;
const FOOTER: f32 = 32.0;
/// How often worktrees and their git status are read again.
const REFRESH: Duration = Duration::from_secs(5);
/// A timed refresh that found nothing new still redraws once the window has gone this long
/// undrawn, for what reads the clock as it draws ("just now", "3m ago").
const CLOCK_REDRAW: Duration = Duration::from_secs(30);

/// Whether a refresh that landed redraws: always when something asked for it (a change seen,
/// a session ending), else only when what it read differs from what is shown, or the clock
/// labels have gone [`CLOCK_REDRAW`] without a redraw.
fn refresh_redraws(asked: bool, changed: bool, undrawn: Duration) -> bool {
    asked || changed || undrawn >= CLOCK_REDRAW
}


/// A worktree's session tabs, in panes. Every worktree keeps its own, and switching worktrees
/// only switches which set shows: the processes keep running.
type TabSet = crate::panes::Layout<OpenTab>;
/// One pane's tabs.
type TabPane = crate::panes::Pane<OpenTab>;
/// What runs once the folder has been read again: see [`Shell::reload_then`].
type AfterLoad = Box<dyn FnOnce(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// Something waiting for a read: the first read number that will do, and where it was asked
/// for. It runs only in that globe (and company, when it names one): a switch meanwhile drops
/// it, so it never acts on a company it wasn't meant for.
struct Waiting {
    n: u64,
    globe: Option<String>,
    company: Option<PathBuf>,
    then: AfterLoad,
}

pub struct Shell {
    root: Option<PathBuf>,
    companies: Vec<CompanyView>,
    /// The globes on this Mac, for the switcher (the active one's companies are `companies`).
    globes: Vec<data::GlobeView>,
    /// The globe switcher at the top of the rail.
    globe_menu: organisms::globes::GlobeMenu,
    company_search: organisms::company_search::CompanySearch,
    /// ⌘K in Companies mode: search inside the company.
    company_find: organisms::company_find::CompanyFind,
    globe_settings: pages::globe_settings::GlobeSettings,
    /// Settings › Phones: the phone link and the code shown.
    phones: pages::phones::PhonesUi,
    /// Settings › Computers & phones: the Loomfox Cloud computer, as last read.
    cloud: pages::cloud_computer::CloudUi,
    /// Settings › Notifications' open sound picker, and the last notice sound played.
    notice_sounds: organisms::notifications::NoticeSounds,
    /// New globe, while it is open: a full page in place of the mode.
    new_globe: Option<pages::new_globe::NewGlobeUi>,
    git: HashMap<PathBuf, GitStatus>,
    mono: SharedString,
    mode: usize,
    company: usize,
    /// Companies mode: its page and what its dialogs hold.
    co: templates::companies::CompaniesUi,
    /// Needs you's reply page (and Home's message rows opened in place).
    rp: pages::reply_page::ReplyUi,
    /// Home's Give someone a task.
    home: pages::company_home::HomeComposer,
    /// The task page: which task, its tab, and its reply box.
    tp: pages::task_page::TaskPageUi,
    /// The channel shown, its thread, composer and New channel.
    ch: pages::channels::ChannelUi,
    /// Settings › a worker, Connectors, Skills library and You.
    ws: organisms::worker_settings::WorkerSettingsUi,
    /// Settings › Hire a worker, beyond the shared `new_fox` form.
    hire: pages::hire_page::HireUi,
    wf: pages::workflows::WorkflowUi,
    /// Storefront's waitlist form.
    sf: pages::storefront::StorefrontUi,
    /// Direct › the lead: drafting a workflow by talking it through.
    direct: organisms::workflow_chat::DirectUi,
    /// The task page's messages to you, read this visit.
    task_mail: organisms::task_mail::TaskMailUi,
    /// The menu bar's state and dialogs.
    bar: organisms::menu_bar::MenuBarUi,
    /// New company, while it is open: a full page in place of the mode.
    new_co: Option<pages::new_company::NewCo>,
    /// The new company's CEO drafting its first hires and tasks.
    kickoff: Option<pages::new_company::KickoffRun>,
    /// Settings › Storage: the last scan and measure.
    storage: organisms::storage::StorageUi,
    /// Each AI agent's plan usage: the status bar's Plans and its popover.
    plans: organisms::plans::PlansUi,
    /// Code mode's footer: the bot budgets sheet from All N bots.
    budgets: organisms::budgets::BudgetsUi,
    /// The selected worktree's folder.
    selected: Option<PathBuf>,
    right_tab: usize,
    /// The Files panel.
    files: gpui::Entity<crate::shell::organisms::files_panel::FilesPanel>,
    tab_sets: HashMap<PathBuf, TabSet>,
    menu: Menu,
    agents: Agents,
    agent_settings: AgentSettings,
    new_fox: NewFoxForm,
    profile: molecules::portraits::ProfileForm,
    /// Code mode's Bot profile card and its full profile sheet.
    bot_card: organisms::bot_card::BotCardUi,
    skills_sheet: organisms::skills_sheet::SkillsSheet,
    /// Companies › Skills.
    skl: pages::skills_library::SkillsUi,
    /// Companies › Designs: its search and filters, the design open and New design.
    ds: pages::designs::DesignsUi,
    /// Companies › Bots.
    bots: pages::bots::BotsUi,
    /// Companies › Tasks.
    tk: pages::tasks_page::TasksUi,
    updates: organisms::update_card::UpdateState,
    tasks: organisms::tasks::TaskUi,
    /// The right panel's Source control and Checks, and Review changes (code-right).
    right: organisms::review_changes::RightUi,
    /// The right panel's MCP servers and Settings › Connectors › Your agents.
    mcp: organisms::mcp_panel::McpUi,
    projects: organisms::projects::ProjectsUi,
    workers: organisms::workers::WorkersUi,
    activity: organisms::activity::ActivityUi,
    /// The top bar's bell, its popover and the toasts.
    notify: organisms::notify_center::NotifyUi,
    panes: organisms::pane_view::PanesUi,
    commands: organisms::commands_menu::CommandsUi,
    onboarding: pages::onboarding::OnboardingUi,
    /// Installing agents: the confirm sheet and each install's terminal.
    install: organisms::agent_install::InstallUi,
    /// Changed files' status letters in rows with a file tab open, by full path.
    file_status: HashMap<PathBuf, char>,
    /// Startup is putting tabs back (in their saved panes).
    restoring_now: bool,
    /// The reads of the folder off the UI thread: which may run, and which may be shown.
    loads: loads::Loads,
    /// What waits for a read begun after it was asked for (a page that opens what was just
    /// made): by the first read number that will do.
    after_load: Vec<Waiting>,
    /// A globe switched to whose companies are being read: its loading page shows meanwhile.
    globe_loading: Option<String>,
    /// This window: a read that lands runs what waits for it with the window.
    window: gpui::AnyWindowHandle,
    refreshing: bool,
    /// A refresh was asked for while one was running: run another after it, since the running
    /// one may have read the folders before the change that asked.
    refresh_again: bool,
    /// A refresh that must redraw when it lands was asked for (see [`refresh_redraws`]).
    refresh_loud: bool,
    /// When the window was last drawn.
    drawn_at: std::time::Instant,
    /// Stale references were looked for once, on the first load.
    pruned_once: bool,
    /// Host sessions this app has shown (or closed, or settled), by host pid and session id (a
    /// new host numbers its sessions from 1 again): only others are picked up.
    seen_sessions: std::collections::HashSet<(u32, u64)>,
    /// The host connection whose sessions were last picked up ([`crate::host::generation`]).
    host_generation: u64,
    /// The host answering now is of another build (its pid): swapped at a quiet moment, or by
    /// "Finish update: sessions resume when opened".
    stale_host: Option<u32>,
    /// This app has swapped a host once: the one it started is its own build, and another
    /// build's app sharing the folder isn't fought over.
    host_swapped: bool,
    /// Watches the Loomfox folder for changes made outside the app (the CLI, an agent).
    _watcher: Option<notify::RecommendedWatcher>,
    _subscriptions: Vec<Subscription>,
    /// Saves the window's place once it has stopped moving or resizing for a moment.
    window_save: Option<gpui::Task<()>>,
    /// Focus when nothing inside has it (Companies or Market mode, where no tab is drawn), so
    /// the menu bar's items still find their handlers.
    root_focus: gpui::FocusHandle,
    /// Settings just closed: what had focus there isn't drawn any more, which would leave every
    /// menu item (⌘, included) without a handler. The next frame focuses the app again.
    refocus: bool,
}

impl Shell {
    pub fn new(root: Option<PathBuf>, mono: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The globe Settings › Globes says a launch opens (else the one left active last time,
        // else the first); set before anything is loaded.
        let globes = data::globes(root.as_deref());
        let saved_state = crate::ui_state::UiState::load();
        let accounts: Vec<&str> = globes.iter().map(|globe| globe.account.as_str()).collect();
        let active = data::launch_globe(&accounts, saved_state.view.globe.as_deref(), &saved_state.globes.launch)
            .map(|ix| &globes[ix]);
        data::set_active_globe(active.map(|globe| globe.account.clone()), active.map(|globe| globe.hue).unwrap_or(0));
        // What an older Loomfox left to finish, once; reloads only read.
        data::migrate(root.as_deref());
        let companies = data::load(root.clone());
        let git = data::statuses(&companies);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_quiet(cx);
            }
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                if this.update(cx, |this, cx| this.refresh_quiet(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let files = cx.new(crate::shell::organisms::files_panel::FilesPanel::new);
        let file_events = cx.subscribe_in(&files, window, |this: &mut Self, _, event, window, cx| match event {
            crate::shell::organisms::files_panel::FilesEvent::Open(path, line, focus_tab) => {
                this.open_file(path.clone(), window, cx);
                if !focus_tab {
                    let handle = gpui::Focusable::focus_handle(&this.files, cx);
                    window.focus(&handle, cx);
                }
                if let Some(line) = *line
                    && let Some(Tab::Viewer(view)) = this.active_tab().map(|tab| &tab.tab)
                {
                    view.update(cx, |view, cx| view.go_to_line(line, cx));
                }
            },
        });
        let search = cx.new(|cx| TextInput::new(cx).placeholder(t!("search.placeholder")));
        let search_events = cx.subscribe(&search, |this: &mut Self, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                this.menu.highlight = 0;
                this.menu.submenu = None;
                cx.notify();
            }
        });
        let company_find = cx.new(|cx| TextInput::new(cx).bare());
        let company_find_events = cx.subscribe(&company_find, |this: &mut Self, _, event: &InputEvent, cx| {
            if let InputEvent::Change(text) = event {
                this.company_search.highlight = organisms::company_search::first_row(text, this.company);
                cx.notify();
            }
        });
        let company_scope = cx.new(|cx| TextInput::new(cx).bare());
        let company_scope_events = cx.subscribe(&company_scope, |this: &mut Self, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                this.company_find_changed(cx);
            }
        });
        let globe_rename = cx.new(|cx| TextInput::new(cx).bare().placeholder("Globe name"));
        let globe_rename_events = cx.subscribe(&globe_rename, |this: &mut Self, _, event: &InputEvent, cx| {
            if let InputEvent::Submit(_) = event {
                this.save_globe_rename(cx);
            }
        });
        let agent_name = cx.new(|cx| TextInput::new(cx).placeholder("My agent"));
        let agent_command = cx.new(|cx| TextInput::new(cx).placeholder("my-agent"));
        let agent_args = cx.new(|cx| TextInput::new(cx).placeholder("--flag"));
        let codex_model = cx.new(|cx| TextInput::new(cx).placeholder("A model your Codex account can run"));
        let devin_key = cx.new(|cx| TextInput::new(cx).placeholder("cog_…").password());
        let ollama_host = cx.new(|cx| TextInput::new(cx).placeholder(loomfox_core::ollama::DEFAULT_HOST));
        let mut shell = Self {
            root,
            companies,
            globes,
            globe_menu: Default::default(),
            company_search: organisms::company_search::CompanySearch::new(company_find),
            company_find: organisms::company_find::CompanyFind::new(company_scope),
            globe_settings: pages::globe_settings::GlobeSettings::new(globe_rename),
            phones: Default::default(),
            cloud: Default::default(),
            notice_sounds: Default::default(),
            new_globe: None,
            git,
            mono,
            mode: CODE_MODE,
            company: 0,
            co: templates::companies::CompaniesUi {
                org_focus: Some(cx.focus_handle()),
                nyd: pages::approval_detail::DetailUi { focus: Some(cx.focus_handle()), ..Default::default() },
                ny: pages::needs_you::NyUi { focus: Some(cx.focus_handle()), ..Default::default() },
                ..Default::default()
            },
            rp: pages::reply_page::ReplyUi { focus: Some(cx.focus_handle()), ..Default::default() },
            home: pages::company_home::HomeComposer::new(cx),
            tp: pages::task_page::TaskPageUi::new(cx),
            ch: pages::channels::ChannelUi::new(cx),
            ws: organisms::worker_settings::WorkerSettingsUi::new(cx),
            hire: pages::hire_page::HireUi::new(cx),
            wf: pages::workflows::WorkflowUi::new(cx),
            sf: pages::storefront::StorefrontUi::new(cx),
            direct: organisms::workflow_chat::DirectUi::new(cx),
            task_mail: Default::default(),
            bar: Default::default(),
            new_co: None,
            kickoff: None,
            storage: Default::default(),
            plans: Default::default(),
            budgets: organisms::budgets::BudgetsUi::new(cx),
            selected: None,
            right_tab: 0,
            files,
            tab_sets: HashMap::new(),
            menu: Menu {
                open: false,
                search,
                highlight: 0,
                submenu: None,
                run_as: None,
                others: false,
                all_bots: false,
                files: Vec::new(),
                files_of: None,
                indexing: None,
                trigger: Default::default(),
                commands: Vec::new(),
            },
            agents: Agents::new(),
            agent_settings: AgentSettings {
                open: false,
                name: agent_name,
                command: agent_command,
                args: agent_args,
                codex_model,
                ollama_host,
                devin_key,
                devin_note: None,
                editing: None,
                error: None,
            },
            new_fox: NewFoxForm::new(cx),
            updates: organisms::update_card::UpdateState::new(),
            profile: molecules::portraits::ProfileForm::new(cx),
            bot_card: organisms::bot_card::BotCardUi::new(cx),
            skills_sheet: organisms::skills_sheet::SkillsSheet::new(cx),
            skl: pages::skills_library::SkillsUi::new(cx),
            ds: pages::designs::DesignsUi::new(cx),
            bots: pages::bots::BotsUi::new(cx),
            tk: pages::tasks_page::TasksUi::new(cx),
            tasks: organisms::tasks::TaskUi::new(cx),
            right: organisms::review_changes::RightUi::new(cx),
            mcp: organisms::mcp_panel::McpUi::new(cx),
            projects: organisms::projects::ProjectsUi::new(cx),
            workers: organisms::workers::WorkersUi::default(),
            activity: organisms::activity::ActivityUi::new(cx),
            notify: organisms::notify_center::NotifyUi::new(cx),
            panes: organisms::pane_view::PanesUi::new(cx),
            commands: organisms::commands_menu::CommandsUi::new(cx),
            onboarding: pages::onboarding::OnboardingUi::new(cx),
            install: organisms::agent_install::InstallUi::default(),
            file_status: HashMap::new(),
            restoring_now: false,
            loads: Default::default(),
            after_load: Vec::new(),
            globe_loading: None,
            window: window.window_handle(),
            refreshing: false,
            refresh_again: false,
            refresh_loud: false,
            drawn_at: std::time::Instant::now(),
            pruned_once: false,
            seen_sessions: Default::default(),
            host_generation: 0,
            stale_host: None,
            host_swapped: false,
            _watcher: None,
            _subscriptions: vec![activation, search_events, company_find_events, company_scope_events, globe_rename_events, file_events],
            window_save: None,
            root_focus: cx.focus_handle(),
            refocus: false,
        };
        // Screenshot builds keep a fixed window, so their shots stay comparable.
        if !cfg!(feature = "screenshot") {
            let place = cx.observe_window_bounds(window, |this, window, cx| {
                let saved = crate::window_state::SavedWindow::from_bounds(window.window_bounds());
                this.window_save = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    let _ = this.update(cx, |this, _| this.remember_window(saved));
                }));
            });
            shell._subscriptions.push(place);
        }
        // Quitting hangs up on every tab's process: record it in their session files.
        let quit = cx.on_app_quit(|this, cx| {
            let views: Vec<_> =
                this.tab_sets.values().flat_map(|set| set.tabs()).filter_map(|tab| tab.terminal().cloned()).collect();
            for view in views {
                view.update(cx, |view, _| view.record_hangup());
            }
            async {}
        });
        shell._subscriptions.push(quit);
        // A group's inline name: Return keeps it, and so does a click away.
        let group_named = cx.subscribe(&shell.projects.group_name, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Submit(_) = event {
                this.finish_group_edit(true, cx);
            }
        });
        shell._subscriptions.push(group_named);
        shell.wire_workflows(cx);
        shell.wire_task_panel_edge(cx);
        shell.start_workflow_ticks(cx);
        shell.watch_front_agents(cx);
        shell.watch_pull_requests(cx);
        // Settings › a project: Return saves its name, its letters, or its colour; Settings ›
        // Company, the company's name.
        for (input, save) in [
            (shell.projects.settings_name.clone(), Shell::save_settings_name as fn(&mut Shell, &mut Context<Shell>)),
            (shell.projects.company_name.clone(), Shell::save_company_name),
            (shell.projects.settings_letters.clone(), Shell::save_settings_letters),
            (shell.projects.settings_hex.clone(), Shell::save_settings_hex),
            (shell.projects.settings_setup.clone(), Shell::save_project_setup),
            (shell.projects.settings_copy.clone(), Shell::save_project_setup),
        ] {
            let saved = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                if let InputEvent::Submit(_) = event {
                    save(this, cx);
                }
            });
            shell._subscriptions.push(saved);
        }
        for input in [shell.projects.settings_search.clone(), shell.activity.search.clone()] {
            let searched = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change(_) = event {
                    cx.notify();
                }
            });
            shell._subscriptions.push(searched);
        }
        let group_handle = gpui::Focusable::focus_handle(shell.projects.group_name.read(cx), cx);
        let group_blur = cx.on_blur(&group_handle, window, |this, _, cx| this.finish_group_edit(true, cx));
        shell._subscriptions.push(group_blur);
        // The bot page's fields: its Save bar shows once one differs from what is saved. Return
        // saves nothing on its own; Save or ⌘S does.
        for input in [
            shell.ws.name.clone(),
            shell.ws.role.clone(),
            shell.ws.model.clone(),
            shell.ws.monthly.clone(),
            shell.ws.per_task.clone(),
            shell.ws.soul.clone(),
            shell.ws.instructions.clone(),
        ] {
            let typed = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
            shell._subscriptions.push(typed);
        }
        let mcp = cx.subscribe(&shell.ws.mcp_target, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Submit(_) = event {
                this.ws_add_mcp(cx);
            }
        });
        shell._subscriptions.push(mcp);
        let mcp_inputs = shell.mcp_subscriptions(cx);
        shell._subscriptions.extend(mcp_inputs);
        let site = cx.subscribe(&shell.ws.site, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Submit(_) = event {
                this.ws_add_site(cx);
            }
        });
        shell._subscriptions.push(site);
        // The Library list narrows as its search is typed in.
        let filter = cx.subscribe(&shell.skills_sheet.filter, |_, _, _: &InputEvent, cx| cx.notify());
        shell._subscriptions.push(filter);
        // So does Companies › Skills' table.
        let skills_search = cx.subscribe(&shell.skl.search, |_, _, _: &InputEvent, cx| cx.notify());
        shell._subscriptions.push(skills_search);
        // And Companies › Bots' rows.
        let bots_search = cx.subscribe(&shell.bots.search, |_, _, _: &InputEvent, cx| cx.notify());
        shell._subscriptions.push(bots_search);
        // The setup flow's worker preview follows the name and role as they are typed.
        for input in [shell.new_fox.name.clone(), shell.new_fox.role.clone()] {
            let typed = cx.subscribe(&input, |this, _, _: &InputEvent, cx| {
                if this.onboarding.open {
                    cx.notify();
                }
            });
            shell._subscriptions.push(typed);
        }
        // Return in the first step's name field goes on, as Continue does.
        let submit = cx.subscribe_in(&shell.onboarding.company_name, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Submit(_) if this.onboarding.open => this.setup_continue(window, cx),
                // The initials follow the name as it is typed.
                InputEvent::Change(_) => cx.notify(),
                _ => {},
            }
        });
        shell._subscriptions.push(submit);
        // The first step's name: the company's default name follows it; Return goes on.
        let named = cx.subscribe_in(&shell.onboarding.user_name, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Submit(_) if this.onboarding.open => this.setup_continue(window, cx),
                InputEvent::Change(_) => this.follow_user_name(cx),
                _ => {},
            }
        });
        shell._subscriptions.push(named);
        // The first step's globe: the folder line follows it; Return goes on.
        let globe_named = cx.subscribe_in(&shell.onboarding.globe_name, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Submit(_) if this.onboarding.open => this.setup_continue(window, cx),
                InputEvent::Change(_) => cx.notify(),
                _ => {},
            }
        });
        shell._subscriptions.push(globe_named);
        // A clone is named for its URL: the line under it follows.
        let url = cx.subscribe(&shell.tasks.new_project.url, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change(_)) {
                this.follow_project_source(cx);
            }
        });
        shell._subscriptions.push(url);
        if std::env::var_os("LOOMFOX_LOG_UPDATE").is_some() {
            eprintln!("loomfox: started pid {} build {}", std::process::id(), crate::update::BUILD_ID);
        }
        shell.watch_for_updates(cx);
        // The globe resolved above is the one kept (a fallback included), so a globe made later
        // that sorts first never takes its place.
        let active = data::active_account();
        if let Some(account) = active.clone() {
            shell.projects.state.view.globe = active;
            shell.projects.state.globes.opened.insert(account, loomfox_core::time::now_secs());
            shell.projects.state.save();
        }
        // "Ask me which globe": the switcher opens over the rail.
        if shell.projects.state.globes.launch == crate::ui_state::LaunchGlobe::Ask && shell.globes.len() > 1 {
            shell.globe_menu.open = true;
        }
        // References left from an earlier run to a project folder that is gone now.
        shell.forget_missing_projects(&[], cx);
        shell.restoring_now = true;
        shell.restore_tabs(cx);
        shell.restoring_now = false;
        shell.finish_restore();
        shell.follow_changes(cx);
        shell.poll_sessions(cx);
        shell.start_storage(cx);
        if !shell.companies.is_empty() {
            // Code mode opens on the first company with code to show.
            let first =
                shell.companies.iter().position(|company| company.code_projects().next().is_some()).unwrap_or(0);
            shell.select_company(first, window, cx);
        }
        shell.mode = launch_mode(shell.projects.state.view.last_mode.as_deref(), shell.saved_path());
        shell.restore_last_place(window, cx);
        crate::ui::motion::prime();
        pages::onboarding::prime_default_company_name();
        shell.check_setup(cx);
        shell
    }

    /// Reads the worktrees and their git status again, off the UI thread, and redraws when it
    /// lands.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_loud = true;
        self.refresh_quiet(cx);
    }

    /// [`Self::refresh`] for the timer and the window coming to the front: redraws only if what
    /// it read differs from what is shown (or the clock labels are due).
    fn refresh_quiet(&mut self, cx: &mut Context<Self>) {
        // Plan usage is asked at most every 5 minutes (refresh_plans keeps to that).
        self.refresh_plans(false, cx);
        // A run macOS held starts again once macOS lets Loomfox in.
        self.watch_macos(cx);
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let root = self.root.clone();
        // File tabs show their file's git status.
        let with_files: Vec<PathBuf> = self
            .tab_sets
            .iter()
            .filter(|(_, set)| set.tabs().any(|tab| matches!(tab.tab, Tab::Viewer(_) | Tab::Markdown(_))))
            .map(|(path, _)| path.clone())
            .collect();
        let numbers = self.loads.numbers();
        let task = cx.background_executor().spawn(async move {
            data::scan_usage(root.clone());
            let globes = data::globes(root.as_deref());
            let read = loads::Read::now(&numbers, root);
            let files: HashMap<PathBuf, char> = with_files
                .iter()
                .flat_map(|dir| {
                    let statuses = loomfox_core::git::file_statuses(dir).unwrap_or_default();
                    statuses.into_iter().map(move |(letter, path)| (dir.join(path), letter))
                })
                .collect();
            (globes, read, files)
        });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let (globes, read, files) = task.await;
            let _ = cx.update_window(window, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.refreshing = false;
                    let mut changed = this.file_status != files;
                    this.file_status = files;
                    // A Markdown tab's relative links turn on and off as their files come and go.
                    let markdown: Vec<_> = this
                        .tab_sets
                        .values()
                        .flat_map(|set| set.tabs())
                        .filter_map(|tab| match &tab.tab {
                            Tab::Markdown(view) => Some(view.clone()),
                            _ => None,
                        })
                        .collect();
                    for view in markdown {
                        view.update(cx, |view, cx| view.recheck_links(cx));
                    }
                    // A newer read (a change the app made just now, a globe switch) is shown
                    // already: these companies are older than it.
                    if this.loads.land(read.n) {
                        changed |= this.globes != globes;
                        this.globes = globes;
                        changed |= this.apply(read.companies, read.git, cx);
                    }
                    if refresh_redraws(this.refresh_loud && !this.refresh_again, changed, this.drawn_at.elapsed()) {
                        cx.notify();
                    }
                    this.run_after_loads(window, cx);
                    if std::mem::take(&mut this.refresh_again) {
                        this.refresh_quiet(cx);
                    } else {
                        this.refresh_loud = false;
                    }
                })
            });
        })
        .detach();
    }

    /// Reads the Loomfox folder again (after a change the app made), off the UI thread; what
    /// was read is shown when it lands. Asked for while a read runs, one more follows it.
    pub(in crate::shell) fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.loads.begin() {
            return;
        }
        let (root, numbers) = (self.root.clone(), self.loads.numbers());
        let read = cx.background_spawn(async move { loads::Read::now(&numbers, root) });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = cx.update_window(window, |_, window, cx| this.update(cx, |this, cx| this.land_reload(read, window, cx)));
        })
        .detach();
    }

    /// [`Self::reload`], then `then` once a read begun after this call is shown: for what
    /// looks up what the change just made (a new channel to open, the next request).
    pub(in crate::shell) fn reload_then(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let wanted = self.loads.upcoming();
        let company = self.current_company().map(|company| company.path.clone());
        self.wait_for_read(wanted, company, then);
        self.reload(cx);
    }

    /// Queues `then` for the first shown read numbered `n` or newer, bound to the active globe
    /// and, when given, to `company` being the one shown.
    pub(in crate::shell) fn wait_for_read(
        &mut self,
        n: u64,
        company: Option<PathBuf>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.after_load.push(Waiting { n, globe: data::active_account(), company, then: Box::new(then) });
    }

    /// Reads the folder now, on the UI thread. Only for the few places that can't go on until
    /// it is read (see the pull request that brought `reload` off the UI thread).
    pub(in crate::shell) fn reload_now(&mut self, cx: &mut Context<Self>) {
        let read = loads::Read::now(&self.loads.numbers(), self.root.clone());
        self.show_read(read, cx);
        // What waits for a read is run with the window, just after.
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let _ = cx.update_window(window, |_, window, cx| this.update(cx, |this, cx| this.run_after_loads(window, cx)));
        })
        .detach();
    }

    /// Shows what `read` found unless a newer read is shown already: whether it was.
    pub(in crate::shell) fn show_read(&mut self, read: loads::Read, cx: &mut Context<Self>) -> bool {
        if !self.loads.land(read.n) {
            return false;
        }
        self.apply(read.companies, read.git, cx);
        self.rename_design_tabs(cx);
        cx.notify();
        // A move from the command line on Needs you that changed waits the settle delay again.
        if self.mode == COMPANIES_MODE && self.co.page == templates::companies::Page::Inbox {
            self.ny_settle_terminal(cx);
        }
        true
    }

    /// The reload came back: shown unless a newer read is, then what waited for it, then one
    /// more read if a change was made while it ran.
    fn land_reload(&mut self, read: loads::Read, window: &mut Window, cx: &mut Context<Self>) {
        self.show_read(read, cx);
        let again = self.loads.finish();
        self.run_after_loads(window, cx);
        if again {
            self.reload(cx);
        }
    }

    /// Runs what waited for a read that has now been shown (or outdone by a newer one).
    pub(in crate::shell) fn run_after_loads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A globe being opened picks its first company before anything that waited runs.
        if self.globe_loading.is_some() {
            return;
        }
        let applied = self.loads.applied();
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.after_load).into_iter().partition(|wait| wait.n <= applied);
        self.after_load = waiting;
        let mut ran = false;
        for wait in ready {
            // Asked for in another globe, or for a company no longer shown: dropped.
            if wait.globe != data::active_account() {
                continue;
            }
            if wait.company.is_some() && wait.company.as_ref() != self.current_company().map(|company| &company.path) {
                continue;
            }
            (wait.then)(self, window, cx);
            ran = true;
        }
        if ran {
            cx.notify();
        }
    }

    /// Takes newly read companies, keeping the selected company and worktree where they still
    /// exist. Whether they or their git status differ from what was shown; the caller redraws.
    fn apply(&mut self, companies: Vec<CompanyView>, git: HashMap<PathBuf, GitStatus>, cx: &mut Context<Self>) -> bool {
        // A load that began before a globe switch brings the other globe's companies: dropped.
        let active = data::active_account();
        if let Some(first) = companies.first()
            && active.is_some()
            && first.globe.file_name().map(|name| name.to_string_lossy().to_string()) != active
        {
            return false;
        }
        let company_path = self.current_company().map(|company| company.path.clone());
        let before = std::mem::replace(&mut self.companies, companies);
        let changed = before != self.companies || self.git != git;
        // A face saved over the same file is read again everywhere it shows (the header, the
        // sidebar, posts, the org chart...): images are cached by path.
        for path in data::changed_portraits(&before, &self.companies) {
            gpui::ImageSource::from(path).remove_asset(cx);
        }
        self.git = git;
        self.company = company_path
            .as_ref()
            .and_then(|path| self.companies.iter().position(|company| &company.path == path))
            .unwrap_or(0)
            .min(self.companies.len().saturating_sub(1));
        // The company shown went away: its DM goes with it.
        if self.current_company().map(|company| &company.path) != company_path.as_ref() {
            self.direct_leave_company();
            self.direct_after_company(cx);
        }
        self.sync_agents(cx);
        self.note_reviews(&before);
        self.forget_missing_projects(&before, cx);
        self.close_gone_reviews();
        let still_there = self.selected.as_ref().is_some_and(|path| self.rows().iter().any(|row| &row.path == path));
        if !still_there {
            self.selected = self.rows().first().map(|row| row.path.clone());
            self.ensure_tabs(cx);
        }
        self.enforce_budgets(cx);
        self.sync_browser_asks(cx);
        self.sync_simulator_asks(cx);
        // The page you are on in Companies is read as things arrive; counting begins on the
        // first load.
        let page = (self.mode == COMPANIES_MODE).then(|| self.co.page.clone());
        self.mark_read(&page.iter().collect::<Vec<_>>());
        // A worker's answer lands in messages.jsonl from its own process.
        self.load_channel(cx);
        self.load_page_data(cx);
        self.sync_notices(cx);
        changed
    }

    /// When a project folder went away (removed, trashed, moved by hand): forgets what points at
    /// it (layouts, quick-command approvals, trusted repositories, Activity), quietly. Nothing
    /// is made again; its sessions in the host are not shown as tabs.
    fn forget_missing_projects(&mut self, before: &[CompanyView], cx: &mut Context<Self>) {
        let paths = |companies: &[CompanyView]| -> std::collections::BTreeSet<PathBuf> {
            companies.iter().flat_map(|company| company.projects.iter().map(|project| project.path.clone())).collect()
        };
        let (old, now) = (paths(before), paths(&self.companies));
        // On the first load, too: references left from a run before the folder went away.
        let first = !std::mem::replace(&mut self.pruned_once, true);
        if !first && old.iter().all(|path| now.contains(path)) {
            return;
        }
        if self.projects.state.prune_missing() {
            self.projects.state.save();
        }
        loomfox_core::git::prune_trusted();
        if self.activity.log.prune_missing_projects() {
            self.activity.log.save();
        }
        // Tab sets of rows that are gone and whose folder is gone too: their programs end with
        // them, as "folder gone" (the host would otherwise keep them running, unseen).
        let rows: std::collections::BTreeSet<PathBuf> = self.rows().iter().map(|row| row.path.clone()).collect();
        let gone: Vec<PathBuf> = self.tab_sets.keys().filter(|path| !rows.contains(*path) && !path.exists()).cloned().collect();
        for path in gone {
            if let Some(set) = self.tab_sets.remove(&path) {
                for view in set.tabs().filter_map(|tab| tab.terminal().cloned()) {
                    view.update(cx, |view, _| view.end(loomfox_core::run_end::How::FolderGone));
                }
            }
        }
    }

    fn select_company(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix != self.company && self.bot_blocks(pages::bot_edit::Leave::Company(ix), cx) {
            return;
        }
        if ix != self.company {
            self.direct_leave_company();
            self.clear_fire_state();
            self.reset_bot_card(cx);
        }
        self.company = ix;
        self.sync_agents(cx);
        self.load_page_data(cx);
        self.direct_after_company(cx);
        let first = self.rows().first().map(|row| row.path.clone());
        self.select_worktree(first, window, cx);
        if self.company_find.open {
            self.company_find.hits.clear();
            self.company_find.query.clear();
            self.company_find_changed(cx);
        }
    }

    fn select_worktree(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        // Another row's header has its own pill: the card of this one goes.
        if self.bot_card.card.as_ref().is_some_and(|(row, _)| Some(row) != path.as_ref()) {
            self.bot_card.card = None;
        }
        self.selected = path;
        if self.right_tab == organisms::right_panel::MCP_TAB {
            self.mcp_opened(cx);
        }
        self.ensure_tabs(cx);
        self.note_recent();
        self.focus_active(window, cx);
        cx.notify();
    }

    /// A worktree gets a shell tab the first time it is shown.
    fn ensure_tabs(&mut self, cx: &mut Context<Self>) {
        // Unit tests never start the user's login shell (its rc files, a PTY thread the test
        // scheduler can't track).
        if cfg!(test) {
            return;
        }
        if let Some(path) = self.selected.clone()
            && !self.tab_sets.contains_key(&path)
        {
            let Some(row) = self.rows().iter().find(|row| row.path == path) else { return };
            // A task not started (or done) has no folder to run in yet.
            if row.task.is_some() && !row.exists {
                return;
            }
            let fox = row.fox.clone();
            self.open_tab(&path, Launch::Shell, fox, cx);
        }
    }

    fn current_company(&self) -> Option<&CompanyView> {
        self.companies.get(self.company)
    }

    fn rows(&self) -> &[WorktreeRow] {
        self.current_company().map(|company| company.rows.as_slice()).unwrap_or_default()
    }

    fn selected_row(&self) -> Option<&WorktreeRow> {
        let path = self.selected.as_ref()?;
        self.rows().iter().find(|row| &row.path == path)
    }

    fn project_of(&self, row: &WorktreeRow) -> Option<&ProjectView> {
        self.current_company()?.projects.get(row.project)
    }

    /// The folder a worktree's tabs run in, and a note when it is not the worktree itself.
    fn cwd(&self, row: &WorktreeRow) -> (PathBuf, Option<&'static str>) {
        if row.exists {
            return (row.path.clone(), None);
        }
        match self.project_of(row) {
            Some(project) if project.path.is_dir() => {
                (project.path.clone(), Some("folder missing · running in the project folder"))
            },
            _ => (
                loomfox_core::platform::home().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")),
                Some("folder missing · running in your home folder"),
            ),
        }
    }

    /// Opens a tab in the worktree at `path`, recorded in its project's `sessions/`.
    /// Opens a tab in the worktree at `path`, running as `fox` (`LOOMFOX_FOX` and the session
    /// record).
    fn open_tab(&mut self, path: &Path, launch: Launch, fox: Option<String>, cx: &mut Context<Self>) {
        self.open_tab_with(path, launch, fox, None, cx);
    }

    /// [`Self::open_tab`] with a first prompt for its agent (a task's): passed as an argument to
    /// an agent that takes one, else typed in once it starts, as the host does; with the
    /// worker's instructions before it for an agent that has no flag for them.
    pub(in crate::shell) fn open_tab_with(
        &mut self,
        path: &Path,
        launch: Launch,
        fox: Option<String>,
        prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_tab_in(path, None, launch, fox, prompt, cx);
    }

    /// [`Self::open_tab_with`] on row `path`, running in folder `cwd` when given (a session
    /// brought from another app resumes where it ran, which may be a folder with no row).
    pub(in crate::shell) fn open_tab_in(
        &mut self,
        path: &Path,
        cwd: Option<PathBuf>,
        launch: Launch,
        fox: Option<String>,
        prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows().iter().find(|row| row.path == path).cloned() else {
            return;
        };
        // The budget hard stop, checked at the launch itself whatever `paused_reason` says.
        let company = self.current_company().map(|company| company.path.clone());
        if let (Launch::Agent(_), Some(fox), Some(company)) = (&launch, &fox, &company)
            && let Some(refusal) = loomfox_core::usage::launch_refusal(company, fox)
        {
            eprintln!("loomfox: {refusal}");
            self.co.launch_refused = Some(refusal);
            cx.notify();
            return;
        }
        // A bot set to Ollama whose run can't be made (no tag, a broken host) isn't started.
        if let (Launch::Agent(spec), Some(fox), Some(company)) = (&launch, &fox, &company)
            && let Err(error) = loomfox_core::ollama::run_for(company, fox, spec.caps)
        {
            eprintln!("loomfox: {error}");
            self.co.launch_refused = Some(error);
            cx.notify();
            return;
        }
        if matches!(launch, Launch::Agent(_)) {
            self.co.launch_refused = None;
        }
        let Some(company) = self.current_company() else {
            return;
        };
        let Some(project) = self.project_of(&row) else {
            return;
        };
        let cwd = cwd.unwrap_or_else(|| self.cwd(&row).0);
        let mut env = HashMap::new();
        env.insert("LOOMFOX_COMPANY".to_string(), company.name.clone());
        env.insert("LOOMFOX_PROJECT".to_string(), project.id.clone());
        if let Some(fox) = &fox {
            env.insert("LOOMFOX_FOX".to_string(), fox.clone());
        }
        let tab_fox = fox.clone();
        let task_key = row.task.as_ref().map(|task| task.key.clone());
        if let Some(key) = &task_key {
            env.insert("LOOMFOX_TASK".to_string(), key.clone());
        }
        let mut record = match SessionFile::new(&project.path.join("sessions")) {
            Ok(file) => Some(Record {
                file,
                fox,
                company: Some(company.name.clone()),
                project: Some(project.id.clone()),
                task: task_key.clone(),
                prompt_arg: false,
            }),
            Err(error) => {
                eprintln!("loomfox: no session record for {}: {error}", project.path.display());
                None
            },
        };
        // Every agent tab is a dispatch, as with `loomfox task start --agent`: a number other
        // sessions can mail, and (with a worker) a private copy of its memory. Its mail then
        // comes from a known sender rather than an unregistered agent.
        if let (Launch::Agent(spec), Some(record)) = (&launch, &record) {
            let core_project = loomfox_core::Project::open(&project.path);
            let started = loomfox_core::dispatch::start(
                &company.path,
                loomfox_core::dispatch::NewRun {
                    project: &core_project,
                    task: row.task.as_ref().map(|task| task.id.clone().unwrap_or_else(|| task.key.clone())),
                    worker: tab_fox.clone(),
                    by: Some(loomfox_core::fox::GOD.to_string()),
                    goal: row.task.as_ref().and_then(|task| task.goal),
                    channel: None,
                    agent: spec.id.clone(),
                    session_id: record.file.id.clone(),
                    session_file: record.file.path.clone(),
                },
            );
            match started {
                Ok(run) => {
                    env.insert("LOOMFOX_DISPATCH".to_string(), run.n.to_string());
                    if let Some(memory) = &run.memory {
                        env.insert("LOOMFOX_MEMORY".to_string(), memory.to_string_lossy().into_owned());
                    }
                },
                Err(error) => eprintln!("loomfox: the tab wasn't recorded as a dispatch: {error}"),
            }
        }
        // The worker's model, instructions and connectors, ahead of the agent's own arguments.
        let mut launch = launch;
        // The first prompt, after the worker's instructions for an agent with no flag for them.
        let mut setup = loomfox_core::worker::SessionSetup::default();
        if let (Launch::Agent(spec), Some(fox)) = (&mut launch, &tab_fox) {
            let skills = loomfox_host::dir().map(|dir| loomfox_core::session_skills::scratch(&dir));
            let session = skills.as_deref().zip(record.as_ref().map(|record| record.file.id.as_str()));
            match loomfox_core::worker::session_args(&company.path, fox, &spec.id, spec.caps, &project.path.join("sessions"), session) {
                Ok(mut got) => {
                    // Its connectors' config file is kept with the tab's session, and goes when it
                    // ends; a tab with no session record, or one whose record can't be kept,
                    // starts without it.
                    if let Some(config) = got.mcp_config.clone() {
                        let kept = record.as_ref().map(|record| loomfox_core::dispatch::record_launch_servers(&record.file.path, &company.path, &got.servers, got.user_setup, Some(&config)));
                        if !matches!(kept, Some(Ok(()))) {
                            if let Some(Err(error)) = kept {
                                eprintln!("loomfox: {fox}'s connectors weren't handed to the tab: {error}");
                            }
                            let _ = std::fs::remove_file(&config);
                            got.mcp_config = None;
                            strip_mcp_config(&mut got.args, &config);
                        }
                    }
                    got.put_on(&mut spec.args, &mut spec.env);
                    setup = got;
                },
                // A bot on Ollama never starts without its provider: that would be the cloud.
                Err(error) if spec.caps.ollama != loomfox_core::agents::Ollama::None && loomfox_core::ollama::runs_on(&company.path, fox) != Ok(loomfox_core::ollama::RunsOn::Cloud) => {
                    eprintln!("loomfox: {error}");
                    self.co.launch_refused = Some(error);
                    cx.notify();
                    return;
                },
                Err(error) => eprintln!("loomfox: {fox}'s settings weren't applied: {error}"),
            }
        }
        // An agent that can be told (Codex) starts in a folder Loomfox made without its trust
        // prompt; any other folder asks.
        if let Launch::Agent(spec) = &mut launch {
            let trust = loomfox_core::worker::trust_args(spec.caps, &loomfox_core::Project::open(&project.path), path);
            spec.args.splice(0..0, trust);
        }
        // An agent that takes the first prompt as an argument gets it there; others get it typed in.
        let mut typed = None;
        if let Launch::Agent(spec) = &mut launch
            && let Some(text) = setup.prompt(prompt)
        {
            if loomfox_agents::catalog::takes_prompt(spec) {
                spec.args.push(text);
                if let Some(record) = &mut record {
                    record.prompt_arg = true;
                }
            } else {
                typed = Some(text);
            }
        }
        let mono = self.mono.clone();
        // How a later app (after a quit or an update) puts the tab back: see `restore_tabs`.
        let meta = serde_json::json!({ "worktree": path.to_string_lossy(), "fox": tab_fox, "task": task_key });
        let view = cx.new(|cx| TerminalView::new(launch, cwd, env, record, meta, mono, cx));
        if let Some(text) = typed {
            // As the host types a first prompt in: after the agent has had time to draw.
            let typed = view.downgrade();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                // Never into the agent's folder-trust prompt (Enter would answer it): the prompt
                // waits until you have answered it in the tab.
                let mut waited = 0;
                while typed.update(cx, |view, _| view.at_trust_prompt()).unwrap_or(false) {
                    // Not answered in an hour: the prompt isn't typed in at all.
                    waited += 1;
                    if waited > 3600 {
                        return;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(1000)).await;
                }
                let _ = typed.update(cx, |view, _| view.inject_paste(&text));
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let _ = typed.update(cx, |view, _| view.inject_text("\r"));
            })
            .detach();
        }
        self.add_terminal_tab(path, view, tab_fox, cx);
    }

    pub(in crate::shell) fn add_terminal_tab(
        &mut self,
        path: &Path,
        view: gpui::Entity<TerminalView>,
        fox: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.watch_terminal(&view, cx);
        self.push_tab(path, OpenTab { tab: Tab::Terminal(view), fox, name: None }, cx);
    }

    /// Follows a terminal tab's view: its titles, statuses and end.
    pub(in crate::shell) fn watch_terminal(&mut self, view: &gpui::Entity<TerminalView>, cx: &mut Context<Self>) {
        let view = view.clone();
        // Titles and statuses change the tab bar and the sidebar.
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&view, |this, _, _: &Exited, cx| this.refresh(cx)).detach();
        cx.subscribe(&view, |this, view, _: &crate::shell::organisms::terminal_view::Resume, cx| this.resume_waiting(&view, cx)).detach();
        // A turn that ends often sends mail first (a done report): count every tab's mail now,
        // so the lead's mail pops as the worker's check draws, not up to two seconds later.
        cx.subscribe(&view, |this, changed, _: &crate::shell::organisms::terminal_view::StatusChanged, cx| {
            // Activity's rows and notifications see the change now, not at the next tick.
            this.watch_sessions(cx);
            let views: Vec<_> = this
                .tab_sets
                .values()
                .flat_map(|set| set.tabs())
                .filter_map(|tab| tab.terminal().cloned())
                .filter(|view| *view != changed)
                .collect();
            for view in views {
                view.update(cx, |view, cx| view.check_mail_now(cx));
            }
        })
        .detach();
        if let Some(key) = view.read(cx).host_key() {
            self.seen_sessions.insert(key);
        }
    }

    /// Shows again the tabs whose programs the session host kept running (or that ended while
    /// no app was open), each in its worktree and as its fox.
    fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let host = crate::host::shared();
        self.host_generation = crate::host::generation();
        let sessions = match host.as_ref().map(|host| host.list()) {
            Some(Ok(sessions)) => sessions,
            Some(Err(error)) => {
                eprintln!("loomfox: no sessions from the session host: {error}");
                crate::data::host_unknown();
                self.settle_runs(cx);
                return;
            },
            None => {
                self.settle_runs(cx);
                return;
            },
        };
        crate::data::set_host_sessions(&sessions);
        let log = std::env::var_os("LOOMFOX_LOG_UPDATE").is_some();
        if log && let Some(host) = &host {
            eprintln!("loomfox: session host pid {} has {} sessions", host.host_pid, sessions.len());
        }
        let _ = self.pick_up(sessions, log, cx);
        // The tabs you hadn't closed that it doesn't run: started again in place, or shown ended.
        self.restore_saved(cx);
        // What ended while no app was open (a crash, a reboot) is recorded before it is shown.
        self.settle_runs(cx);
    }

    /// Ends, off the UI thread, the runs that are over though their records say otherwise
    /// ([`crate::data::reconcile`]), then reloads if any did.
    pub(crate) fn settle_runs(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        // What the tasks' agents did since (asked, stopped, failed) goes to the activity log
        // here, in the reconciliation pass, never from a reload.
        let companies = self.companies.clone();
        cx.spawn(async move |this, cx| {
            let ended = cx
                .background_executor()
                .spawn(async move {
                    let ended = crate::data::reconcile(&root);
                    crate::data::note_states(&companies);
                    ended
                })
                .await;
            if ended > 0 {
                let _ = this.update(cx, |this, cx| this.refresh(cx));
            }
        })
        .detach();
    }

    /// Settles every session the host lists ([`crate::host::settle::settle`]: one whose program
    /// exited is recorded and forgotten, one whose folder is gone is ended and killed, whether
    /// or not it is a tab here), then shows those this app hasn't shown yet, each as a tab in
    /// its row: those from before it started, and those started since by the CLI. Whether it
    /// showed any.
    fn pick_up(&mut self, sessions: Vec<crate::host::Info>, log: bool, cx: &mut Context<Self>) -> bool {
        let Some(host) = crate::host::shared() else { return false };
        let standing = crate::host::settle::settle(&host, sessions);
        let unseen: Vec<crate::host::Info> =
            standing.into_iter().filter(|info| self.seen_sessions.insert((host.host_pid, info.id))).collect();
        let mut restored = Vec::new();
        for info in unseen {
            if self.adopt_waiting(&host, &info, cx) {
                continue;
            }
            let Some(path) = info.meta["worktree"].as_str().map(PathBuf::from) else { continue };
            // A session whose folder is gone (its project was removed or trashed): not a tab.
            if !path.is_dir() {
                continue;
            }
            // One you closed (the host may still list it while its program exits): not a tab.
            if info.meta["session"].as_str().is_some_and(|file| loomfox_core::usage::closed_by_you(Path::new(file))) {
                continue;
            }
            let fox = info.meta["fox"].as_str().map(str::to_string);
            let launch = launch_of(info.meta["launch"].as_str(), info.meta["name"].as_str());
            let mono = self.mono.clone();
            let view = cx.new(|cx| TerminalView::restore(&host, &info, launch, mono, cx));
            restored.push(view.clone());
            self.add_terminal_tab(&path, view, fox, cx);
        }
        let showed = !restored.is_empty();
        if log && showed {
            // What each restored tab shows once its output has been replayed.
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                for view in restored {
                    let Some((pid, text)) = view.read_with(cx, |view, _| view.describe()) else { continue };
                    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|line| !line.is_empty()).collect();
                    eprintln!(
                        "loomfox: restored pid {pid}: {} lines, first {:?}, last {:?}",
                        lines.len(),
                        lines.first().unwrap_or(&""),
                        lines.last().unwrap_or(&"")
                    );
                }
            })
            .detach();
        }
        showed
    }

    /// Opens a tab that isn't a terminal in the selected row, as its fox.
    pub(crate) fn open_view_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else { return };
        // Titles (a page's, an unsaved file's) show in the tab bar.
        match &tab {
            Tab::Terminal(view) => cx.observe(view, |_, _, cx| cx.notify()).detach(),
            Tab::Markdown(view) => {
                cx.observe(view, |_, _, cx| cx.notify()).detach();
                cx.subscribe_in(view, window, |this, _, event: &crate::shell::organisms::markdown::OpenFile, window, cx| {
                    this.open_file(event.0.clone(), window, cx)
                })
                .detach();
            },
            Tab::Viewer(view) => cx.observe(view, |_, _, cx| cx.notify()).detach(),
            Tab::Simulator(view) => cx.observe(view, |_, _, cx| cx.notify()).detach(),
            Tab::Browser(view) => cx.observe(view, |_, _, cx| cx.notify()).detach(),
            Tab::Diff(_) | Tab::Design(_) => {},
        }
        let fox = self.selected_row().and_then(|row| row.fox.clone());
        self.push_tab(&path, OpenTab { tab, fox, name: None }, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Where a Mobile tab opened in the selected row is: its folder (to find an app to build),
    /// and where its screenshots go: the task's files for a task's row, else `screenshots/`.
    fn simulator_place(&self) -> crate::shell::organisms::simulator::Place {
        let Some(row) = self.selected_row() else { return Default::default() };
        let (dir, note) = self.cwd(row);
        crate::shell::organisms::simulator::Place::for_row(row, self.project_of(row).map(|project| project.path.as_path()), note.is_none().then_some(dir))
    }

    /// The folder new files go in: the selected fox's folder, or the project's repo for You.
    fn new_file_dir(&self) -> Option<PathBuf> {
        let row = self.selected_row()?;
        let (cwd, note) = self.cwd(row);
        note.is_none().then_some(cwd)
    }

    pub(crate) fn open_new_tab_kind(&mut self, kind: NewTabKind, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        let mono = self.mono.clone();
        let root = self.current_company().map(|company| company.path.clone());
        let tab = match kind {
            NewTabKind::Browser => Tab::Browser(cx.new(|cx| BrowserView::new(None, window, cx))),
            NewTabKind::Markdown => {
                let Some(dir) = self.new_file_dir() else { return };
                let path = crate::shell::organisms::markdown::untitled_path(&dir);
                // create_new: never truncate a file that appeared since the name was picked.
                if let Err(error) = std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                    eprintln!("loomfox: couldn't create {}: {error}", path.display());
                }
                Tab::Markdown(cx.new(|cx| MarkdownView::new(path, root, mono, window, cx)))
            },
            NewTabKind::Mobile => {
                let place = self.simulator_place();
                Tab::Simulator(cx.new(|cx| SimulatorView::new(place, window, cx)))
            },
        };
        self.open_view_tab(tab, window, cx);
    }

    /// Opens design `id` as a Design tab in the selected row, or goes to its tab there if it is
    /// open already (`LOOMFOX_OPEN_DESIGN`, too).
    pub fn open_design_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        let Some((company, name)) = self.current_company().and_then(|company| Some((company.path.clone(), company.designs.iter().find(|view| view.design.id == id)?.design.name.clone()))) else { return };
        if let Some(set) = self.layout_mut() {
            let open = set.order().into_iter().find_map(|pane| {
                // The same id in another company is another design.
                let ix = set.panes[&pane].tabs.iter().position(|tab| tab.design().is_some_and(|view| view.read(cx).design() == id && view.read(cx).company() == company))?;
                Some((pane, ix))
            });
            if let Some((pane, ix)) = open {
                if let Some(tabs) = set.pane_mut(pane) {
                    tabs.active = ix;
                }
                set.focused = pane;
                self.focus_active(window, cx);
                cx.notify();
                return;
            }
        }
        let (id, shell) = (id.to_string(), cx.entity());
        let tab = Tab::Design(cx.new(|cx| organisms::design_tab::DesignTab::new(&shell, company, id, name, cx)));
        self.open_view_tab(tab, window, cx);
    }

    /// Design tabs take their design's name as just read: a bot may have renamed it.
    fn rename_design_tabs(&mut self, cx: &mut Context<Self>) {
        for set in self.tab_sets.values() {
            for pane in set.panes.values() {
                for tab in &pane.tabs {
                    let Some(view) = tab.design() else { continue };
                    let (company, id) = view.read_with(cx, |view, _| (view.company().to_path_buf(), view.design().to_string()));
                    let found = self.companies.iter().find(|each| each.path == company).and_then(|company| company.designs.iter().find(|each| each.design.id == id));
                    if let Some(found) = found {
                        view.update(cx, |view, _| view.rename(&found.design.name));
                    }
                }
            }
        }
    }

    /// Opens a Browser tab at `url` in the selected row (`LOOMFOX_OPEN_URL`, for checking pages).
    pub fn open_url(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let tab = Tab::Browser(cx.new(|cx| BrowserView::new(Some(url), window, cx)));
        self.open_view_tab(tab, window, cx);
    }

    /// Opens a file from the Files panel: Markdown as a Markdown tab, anything else read-only.
    /// A file already open in the selected row switches to its tab.
    fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(set) = self.active_set_mut() {
            let existing = set.tabs.iter().position(|tab| match &tab.tab {
                Tab::Markdown(view) => view.read(cx).path() == path,
                Tab::Viewer(view) => view.read(cx).path() == path,
                _ => false,
            });
            if let Some(ix) = existing {
                set.active = ix;
                self.focus_active(window, cx);
                cx.notify();
                return;
            }
        }
        let mono = self.mono.clone();
        let root = self.current_company().map(|company| company.path.clone());
        let tab = if crate::shell::organisms::viewer::is_markdown(&path) {
            Tab::Markdown(cx.new(|cx| MarkdownView::new(path, root, mono, window, cx)))
        } else {
            Tab::Viewer(cx.new(|cx| FileViewer::new(path, mono, cx)))
        };
        self.open_view_tab(tab, window, cx);
    }

    /// Closes tab `ix` of the focused pane.
    fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.layout().map(|layout| layout.focused) {
            self.close_tab_in(pane, ix, window, cx);
        }
    }

    /// A menu, dialog or sheet of the app's own is open over whatever is shown, or a tab is
    /// being dragged.
    pub(in crate::shell) fn overlay_open(&self, cx: &App) -> bool {
        self.menu.open
            || self.agent_settings.open
            || self.new_fox.open
            || self.profile.open
            || self.bot_card.open()
            || self.tasks.new_task.open
            || self.tasks.new_project.open
            || self.projects.add.import.open
            || self.tasks.merge.open
            || self.tasks.discard.open
            || self.tasks.status_open
            || self.tasks.more_open
            || self.panes.tab_menu.is_some()
            || self.panes.pane_menu.is_some()
            || self.panes.rename.open
            || self.commands.open.is_some()
            || self.commands.form.open
            || self.commands.confirm.is_some()
            || self.bar.notice.is_some()
            || self.bar.shortcuts
            || self.new_co.is_some()
            || self.bar.settings.is_some()
            || self.bar.pause_all.is_some()
            || self.plans.open
            || self.budgets.open
            || cx.has_active_drag()
    }

    /// Web pages are native views over the window, so GPUI can't draw over them: every page but
    /// the showing one is hidden, and that one too while a menu or dialog is open.
    fn place_browsers(&self, cx: &App) {
        // Every pane's active page shows; none while a tab is dragged (nothing draws over them).
        let showing: Vec<_> = self
            .layout()
            .into_iter()
            .flat_map(|layout| layout.panes.values())
            .filter_map(|pane| pane.active_tab().and_then(OpenTab::browser).map(|view| view.entity_id()))
            .collect();
        let overlay = self.overlay_open(cx);
        let code = self.mode == CODE_MODE;
        // A task page's Browser tab shows its worker's page in Companies.
        let task_page = (self.mode == COMPANIES_MODE).then(|| self.task_browser(cx)).flatten().map(|view| view.entity_id());
        // Companies' own menus and dialogs hide only the task page's browser.
        let task_overlay = overlay
            || self.tp.menu
            || self.tp.status_menu
            || self.tp.assignee_menu
            || self.tp.reply_to_menu
            || self.new_globe.is_some()
            || self.ch.new.is_some()
            || self.co.changes.is_some()
            || self.co.answer.is_some()
            || self.co.set_aside.is_some()
            || self.co.fire.is_some()
            || self.co.make_lead.is_some();
        for view in self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::browser) {
            let browser = view.read(cx);
            // code-center: a Browser tab wears Code mode's chrome there, the plain look elsewhere.
            let company = browser.driver().and_then(|driver| {
                self.companies.iter().find(|company| company.path == driver.company).map(|company| company.name.clone())
            });
            browser.set_code_chrome(code.then(|| company.unwrap_or_default()));
            if code && showing.contains(&view.entity_id()) {
                browser.set_suppressed(overlay);
            } else if task_page == Some(view.entity_id()) {
                browser.set_suppressed(task_overlay);
            } else {
                browser.set_suppressed(true);
            }
        }
        // The design shown (Companies' design page, or the Design tab in front) shows its canvas,
        // under nothing: in Code mode what hides a Browser tab; in Companies the task page's
        // menus and dialogs, the company search and globe menus. The design's own Use dialog,
        // prompt menus and Export menu hide it in both, as does the bell's list, which dims the
        // window. Toasts only push it aside ([`design_canvas::covering`]).
        let mode_overlay = if code { overlay } else { task_overlay || self.company_find.open || self.company_search.open || self.globe_menu.open };
        let design = self.ds_canvas_wanted(cx) && !mode_overlay && !self.ds.overlay_open() && !self.notify.open;
        self.ds.canvas.read(cx).set_suppressed(!design);
    }

    /// The selected row's focused pane.
    fn active_set(&self) -> Option<&TabPane> {
        Some(self.tab_sets.get(self.selected.as_ref()?)?.focused())
    }

    fn active_set_mut(&mut self) -> Option<&mut TabPane> {
        let path = self.selected.clone()?;
        Some(self.tab_sets.get_mut(&path)?.focused_mut())
    }

    /// The selected row's panes.
    fn layout(&self) -> Option<&TabSet> {
        self.tab_sets.get(self.selected.as_ref()?)
    }

    fn layout_mut(&mut self) -> Option<&mut TabSet> {
        let path = self.selected.clone()?;
        self.tab_sets.get_mut(&path)
    }

    fn active_tab(&self) -> Option<&OpenTab> {
        let set = self.active_set()?;
        set.tabs.get(set.active)
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab() {
            let handle = tab.focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// The status a worktree shows: its most urgent tab's.
    /// Switches to tab `ix` of the selected worktree; past the end means the last tab.
    fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(set) = self.active_set_mut()
            && !set.tabs.is_empty()
        {
            set.active = ix.min(set.tabs.len() - 1);
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// The session that speaks for the task whose folder is `path`, with where it stands.
    pub(in crate::shell) fn task_run(&self, path: &Path) -> Option<&crate::data::RunView> {
        let company = self.current_company()?;
        let row = company.rows.iter().find(|row| row.path == path)?;
        let task = row.task.as_ref()?;
        let project = &company.projects.get(row.project)?.id;
        company.home.runs.iter().find(|run| &run.project == project && run.task_key.as_deref() == Some(task.key.as_str()))
    }

}

/// What a session runs, from the id (and name) its host meta or start record gives: a shell,
/// a built-in agent, or a custom one, of which a tab needs only the id and name.
pub(in crate::shell) fn launch_of(id: Option<&str>, name: Option<&str>) -> Launch {
    match id {
        None | Some("shell") => Launch::Shell,
        Some(id) => Launch::Agent(loomfox_agents::catalog::builtins().into_iter().find(|spec| spec.id == id).unwrap_or_else(|| {
            loomfox_agents::catalog::AgentSpec {
                id: id.into(),
                name: name.unwrap_or(id).into(),
                command: String::new(),
                args: Vec::new(),
                env: Vec::new(),
                hooks: loomfox_agents::catalog::Hooks::None,
                builtin: false,
                enabled: true,
                install: None,
                caps: &loomfox_core::agents::NONE,
                recommended: None,
                variant_of: None,
            }
        })),
    }
}

// Screenshot check hooks.
#[cfg(feature = "screenshot")]
impl Shell {
    /// `count` messages wait for what is typed in the active tab.
    pub(crate) fn screenshot_mail_waits(&self, count: usize, cx: &mut Context<Self>) {
        if let Some(view) = self.active_tab().and_then(OpenTab::terminal) {
            view.update(cx, |view, cx| view.screenshot_mail_waits(count, cx));
        }
    }

    /// Types `text` into the active tab.
    pub fn type_into_active(&self, text: &str, cx: &App) {
        if let Some(view) = self.active_tab().and_then(OpenTab::terminal) {
            view.read(cx).type_text(text);
        }
    }

    /// Opens a shell tab in every worktree of the current company that has none.
    pub fn open_all(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.rows().iter().map(|row| row.path.clone()).collect();
        for path in paths {
            if !self.tab_sets.contains_key(&path) {
                let fox = self.rows().iter().find(|row| row.path == path).and_then(|row| row.fox.clone());
                self.open_tab(&path, Launch::Shell, fox, cx);
            }
        }
    }

    /// The first row whose fox (by id or display name) or branch contains `text`.
    pub fn find_row(&self, text: &str) -> Option<PathBuf> {
        let company = self.current_company();
        let lower = text.to_lowercase();
        self.rows()
            .iter()
            .find(|row| {
                row.fox.as_deref().is_some_and(|fox| {
                    fox.contains(text)
                        || company.is_some_and(|company| company.fox_name(fox).to_lowercase().contains(&lower))
                }) || row.label.contains(text)
            })
            .map(|row| row.path.clone())
    }

    /// The session file of the first tab in the worktree at `path`.
    pub fn session_of(&self, path: &Path, cx: &App) -> Option<PathBuf> {
        self.tab_sets.get(path)?.tabs().find_map(OpenTab::terminal)?.read(cx).session_path().map(Path::to_path_buf)
    }

    /// Opens `path` as the Files panel does.
    /// Drops `paths` on the active terminal, as from Finder.
    pub fn drop_on_terminal(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if let Some(view) = self.active_tab().and_then(OpenTab::terminal).cloned() {
            view.update(cx, |view, cx| view.drop_paths(paths, cx));
        }
    }

    pub fn open_file_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(path, window, cx);
    }

    pub fn open_kind(&mut self, kind: NewTabKind, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_tab_kind(kind, window, cx);
    }

    /// In the active Mobile tab, picks the first device whose name contains `needle`.
    /// Returns the device's name, or None while the list is still loading or nothing matches.
    pub fn choose_device(&mut self, needle: &str, cx: &mut Context<Self>) -> Option<String> {
        let Some(Tab::Simulator(view)) = self.active_tab().map(|tab| tab.tab.clone()) else { return None };
        view.update(cx, |view, cx| view.choose_named(needle, cx))
    }

    pub fn select_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.select_worktree(Some(path), window, cx);
    }

    /// Opens Edit profile for the first fox whose id or display name contains `needle`.
    pub fn show_profile(&mut self, needle: &str, window: &mut Window, cx: &mut Context<Self>) {
        let fox = self.current_company().and_then(|company| {
            company.profiles.iter().find(|p| p.id.contains(needle) || p.name.contains(needle)).map(|p| p.id.clone())
        });
        if let Some(fox) = fox {
            self.open_profile(fox, window, cx);
            // The dialog focuses it when first drawn; typed keys may come sooner.
            let handle = gpui::Focusable::focus_handle(self.profile.name.read(cx), cx);
            window.focus(&handle, cx);
        }
    }

    /// Opens New fox's Reports to menu (the dialog must be on screen already).
    pub fn show_reports_menu(&mut self, cx: &mut Context<Self>) {
        self.new_fox.reports_open = true;
        cx.notify();
    }

    /// Opens New fox. With `name`, fills it in (role "tester", the first skill ticked) and
    /// presses Create.
    pub fn show_new_fox(&mut self, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_fox(window, cx);
        // Make it yours, as a blank bot.
        self.hire.onboard.pick = None;
        self.onboard_continue(window, cx);
        if let Some(name) = name {
            let name = name.to_string();
            self.new_fox.name.update(cx, |input, cx| input.set_text(name, window, cx));
            self.new_fox.role.update(cx, |input, cx| input.set_text("tester", window, cx));
            self.new_fox.memory.update(cx, |input, cx| input.set_text("Made by the screenshot check.", window, cx));
            if let Some(skill) = self.current_company().and_then(|company| company.skills.first()) {
                self.new_fox.skills.insert(skill.name.clone());
            }
            self.onboard_to_face(window, cx);
            self.onboard_hire(window, cx);
        }
    }

    /// Opens Hire a worker filled in as a person would: a name, role, both documents, three
    /// skills, the company's three connectors (one read only) and a budget.
    pub fn show_hire_filled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_fox(window, cx);
        let text = [
            (&self.new_fox.name, "Wren"),
            (&self.new_fox.role, "backend engineer"),
            (&self.new_fox.memory, "We deploy on Tuesdays and Thursdays only."),
            (&self.hire.brief, "A backend engineer for our API, careful with migrations"),
            (&self.hire.instructions, "Owns the server code: APIs, data and jobs.\n\n- Write a test before the fix.\n- Run the tests before handing work back."),
            (&self.hire.soul, "Calm and exact. Explains a change in two sentences, then shows the diff."),
            (&self.hire.monthly, "200"),
            (&self.hire.per_task, "15"),
        ];
        for (input, value) in text {
            input.update(cx, |input, cx| input.set_text(value, window, cx));
        }
        self.new_fox.agent = Some("claude".into());
        self.hire.library = ["tdd", "code-review", "diagnosing-bugs"].into_iter().map(String::from).collect();
        self.hire.connectors = ["gh", "linear", "slack"].into_iter().map(String::from).collect();
        self.hire.read_only = vec!["slack".into()];
        // Make it yours with the rest of the form showing.
        self.hire.onboard.pick = None;
        self.onboard_to_face(window, cx);
        self.hire.onboard.more = true;
        cx.notify();
    }

    /// Opens New task for the worker `fox` in the first code project, as its menu's "New task
    /// for {name}" does.
    pub fn show_new_task_for(&mut self, fox: &str, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.current_company().and_then(|company| company.code_projects().next().map(|(ix, _)| ix));
        if let Some(project) = project {
            self.open_new_task(project, window, cx);
            self.assign_new_worktree(Some(fox.to_string()), cx);
        }
    }

    /// Opens bot `fox`'s page (`{id}` or `{id}:{old settings section}`, such as `fern:Browser`)
    /// on the tab that section is on now.
    pub fn show_worker_settings(&mut self, fox: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (id, section) = fox.split_once(':').unwrap_or((fox, ""));
        let tab = pages::bot_edit::settings_tab(section);
        self.open_bot(id, tab, window, cx);
    }

    /// Opens a Companies page for a screenshot: `home`, `inbox`, `workers`, `worker:{id}`, `org`,
    /// `workflows`, `workflow`, `spend`, `skills`, `skills:check`, `skill:{name}`,
    /// `skill-add[:{query}]`, `task:{short id}`, `channel:{name}`, `notes`, `direct:{worker id}`,
    /// `new-channel`, `new-company[:{name}]`, `discovery` or `project:{n}[:{tab}]` (the nth
    /// project, 0 first).
    pub fn show_company_page(&mut self, spec: &str, window: &mut Window, cx: &mut Context<Self>) {
        use templates::companies::Page;
        self.set_mode(COMPANIES_MODE, window, cx);
        let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
        match kind {
            "task" => self.open_task_id(arg, window, cx),
            // `tasks:<spec>`: the Tasks page in a view (see `show_tasks`).
            "tasks" => self.show_tasks(arg, cx),
            // `task-activity:<id>`, `task-related:<id>` and `task-browser:<id>` open the task on
            // that tab.
            "task-activity" | "task-related" | "task-browser" => {
                use crate::shell::pages::task_page::TaskTab;
                self.open_task_id(arg, window, cx);
                self.tp.tab = match kind {
                    "task-activity" => TaskTab::Activity,
                    "task-related" => TaskTab::Related,
                    _ => TaskTab::Browser,
                };
            },
            // Hire a bot: its dialog opens on its own, as on every hire. `hire-goal:<template>`
            // opens it with that template picked, `hire-face:<template>` goes on to Make it
            // yours, `hire-page:<template>` there with Customize everything open,
            // `hire-describe[:<brief>]` shows the brief, and `hire-chat:<name>|<role>|<manager's
            // name>` opens it as a chat's "hire …" does.
            "hire-chat" => {
                let mut parts = arg.splitn(3, '|').map(str::to_string);
                let (name, role, manager) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
                let reports_to = self
                    .current_company()
                    .and_then(|company| company.profiles.iter().find(|fox| fox.name.eq_ignore_ascii_case(&manager)))
                    .map(|fox| fox.id.clone());
                self.open_hire_filled(name, role, reports_to, String::new(), window, cx);
            },
            "hire" | "hire-goal" | "hire-face" | "hire-page" | "hire-describe" => {
                self.open_hire(None, window, cx);
                if kind == "hire" {
                    return;
                }
                if kind == "hire-describe" {
                    self.hire.brief.update(cx, |input, cx| input.set_text(arg, window, cx));
                    self.onboard_describe(true, window, cx);
                    return;
                }
                let pick = (!arg.is_empty()).then(|| arg.to_string());
                self.hire.onboard.pick = pick;
                if kind == "hire-page" {
                    self.onboard_continue(window, cx);
                    self.hire.onboard.more = true;
                    return;
                }
                if kind == "hire-face" {
                    self.onboard_continue(window, cx);
                    // LOOMFOX_SCREENSHOT_TINT: a tint by number.
                    if let Some(tint) = std::env::var("LOOMFOX_SCREENSHOT_TINT").ok().and_then(|t| t.parse().ok()) {
                        self.hire.onboard.tint = tint;
                    }
                }
            },
            // `workflow:<id>` opens a saved workflow; `workflow-status:<id>` its run on Workflows.
            "workflow" | "workflow-status" if !arg.is_empty() => self.show_workflow(arg, kind == "workflow-status", window, cx),
            // A channel (opened as its row does), your notes, or Home with New channel open;
            // LOOMFOX_SCREENSHOT_COMPOSE types into the composer first, to show the @ or / picker.
            "channel" | "notes" | "new-channel" => {
                match kind {
                    "channel" => self.open_channel(arg, cx),
                    "notes" => self.open_notes(cx),
                    _ => {
                        self.go(Page::Home, cx);
                        self.open_new_channel(cx);
                    },
                }
                if let Ok(text) = std::env::var("LOOMFOX_SCREENSHOT_COMPOSE") {
                    let composer = self.ch.composer.clone();
                    composer.update(cx, |input, cx| input.set_text(text, window, cx));
                    let handle = gpui::Focusable::focus_handle(&composer, cx);
                    window.focus(&handle, cx);
                }
            },
            "direct" => {
                self.open_direct(arg.to_string(), cx);
                if let Ok(text) = std::env::var("LOOMFOX_SCREENSHOT_COMPOSE") {
                    let input = self.direct.input.text.clone();
                    input.update(cx, |input, cx| input.set_text(text, window, cx));
                    let handle = gpui::Focusable::focus_handle(&input, cx);
                    window.focus(&handle, cx);
                }
            },
            // New company, with `new-company:<name>` typed as its name.
            "new-company" => {
                self.open_new_company(window, cx);
                if let Some(new) = self.new_co.as_ref().filter(|_| !arg.is_empty()) {
                    new.name.clone().update(cx, |input, cx| input.set_text(arg.to_string(), window, cx));
                }
            },
            // `skills:check` runs Check for updates; `skill:<name>` opens a skill's page;
            // `skill-add` opens Add skill, `skill-add:<query>` searching skills.sh for the query.
            "skills" if arg == "check" => {
                self.go(Page::Skills, cx);
                self.check_skill_updates(cx);
            },
            "skill" => self.open_skill(arg.to_string(), cx),
            "skill-add" => {
                self.go(Page::Skills, cx);
                self.open_add_skill(window, cx);
                if let Some(form) = self.skl.add.as_ref().filter(|_| !arg.is_empty()) {
                    form.query.clone().update(cx, |input, cx| input.set_text(arg.to_string(), window, cx));
                    self.search_skills(cx);
                }
            },
            // A message's page (`reply:<id>`), Home with its row opened in place
            // (`home-reply:<id>`), or approval n asking its requester (`approval-ask:<n>`);
            // LOOMFOX_SCREENSHOT_COMPOSE types into the composer.
            "reply" | "home-reply" | "approval-ask" => {
                let input = match kind {
                    "reply" => {
                        self.go(Page::Reply(arg.to_string()), cx);
                        self.rp.input.as_ref().map(|(_, input)| input.clone())
                    },
                    "home-reply" => {
                        self.go(Page::Home, cx);
                        self.open_home_reply(arg, window, cx);
                        self.rp.input.as_ref().map(|(_, input)| input.clone())
                    },
                    _ => {
                        let n: u32 = arg.parse().unwrap_or(0);
                        self.go(Page::Approval(n), cx);
                        let who = self
                            .current_company()
                            .and_then(|company| company.home.approvals.iter().find(|item| item.n == n).map(|item| self.asker_name(company, item)))
                            .unwrap_or_default();
                        self.open_detail_ask(&who, window, cx);
                        self.co.nyd.note.as_ref().map(|(_, input)| input.clone())
                    },
                };
                if let (Some(input), Ok(text)) = (input, std::env::var("LOOMFOX_SCREENSHOT_COMPOSE")) {
                    input.update(cx, |input, cx| input.set_text(text, window, cx));
                    let handle = gpui::Focusable::focus_handle(&input, cx);
                    window.focus(&handle, cx);
                }
            },
            "project" => {
                let (n, tab) = arg.split_once(':').unwrap_or((arg, ""));
                let id = self.current_company().and_then(|company| {
                    company.projects.iter().filter(|project| !project.hidden).nth(n.parse().unwrap_or(0)).map(|p| p.id.clone())
                });
                if let Some(id) = id {
                    self.open_project_page(&id, cx);
                    self.co.project_tab = crate::shell::pages::project_page::ProjectTab::named(tab);
                }
            },
            _ => {
                let page = match kind {
                    // `inbox:<row>` selects a row of Needs you (from 0), `inbox:history` opens History.
                    "inbox" => {
                        self.co.ny.tab = if arg == "history" { pages::needs_you::NyTab::History } else { pages::needs_you::NyTab::Open };
                        if let Ok(row) = arg.parse::<usize>() {
                            self.ny_select_row(row, cx);
                        }
                        Page::Inbox
                    },
                    // `approval:<n>` opens approval n's page.
                    "approval" => arg.parse().map(Page::Approval).unwrap_or(Page::Inbox),
                    "workers" => Page::Workers,
                    "worker" => {
                        // `worker:<id>:<tab>` opens one of its tabs.
                        let (id, tab) = arg.split_once(':').unwrap_or((arg, ""));
                        self.co.worker_tab = crate::shell::pages::bot_page::BotTab::ALL
                            .into_iter()
                            .find(|each| each.name().split(' ').next().is_some_and(|word| word.eq_ignore_ascii_case(tab)))
                            .unwrap_or_default();
                        Page::Worker(id.to_string())
                    },
                    "org" => Page::Org,
                    "workflows" => Page::Workflows,
                    "workflow" => Page::Workflow,
                    // `design:<id>` opens a design; `design:<id>:<page>` one of its pages. With
                    // `new-design` too, LOOMFOX_SCREENSHOT_COMPOSE types into the prompt box, and
                    // LOOMFOX_SCREENSHOT_DS opens one of its menus (`scope`, `count`, `bot`,
                    // `project`, `export`) or sends it (`send`); LOOMFOX_SCREENSHOT_COMMENT types into the
                    // comment box.
                    "designs" => Page::Designs,
                    "design" | "new-design" => {
                        let page = if kind == "design" {
                            let (id, page) = arg.split_once(':').unwrap_or((arg, ""));
                            self.open_design(id.to_string(), cx);
                            self.ds.page = (!page.is_empty()).then(|| page.to_string());
                            Page::Design(id.to_string())
                        } else {
                            self.open_new_design(window, cx);
                            Page::NewDesign
                        };
                        self.go(page.clone(), cx);
                        if let Ok(text) = std::env::var("LOOMFOX_SCREENSHOT_COMPOSE") {
                            self.ds_compose(&text, window, cx);
                        }
                        match std::env::var("LOOMFOX_SCREENSHOT_DS").as_deref() {
                            Ok("send") => self.ds_send(window, cx),
                            Ok("export") => self.ds_open_export(cx),
                            Ok(menu) => self.ds_open_menu(menu, cx),
                            Err(_) => {},
                        }
                        // The comment box: LOOMFOX_SCREENSHOT_COMMENT typed in, on the version
                        // LOOMFOX_SCREENSHOT_COMMENT_ON names.
                        if let Ok(version) = std::env::var("LOOMFOX_SCREENSHOT_COMMENT_ON") {
                            self.dsc_target(Some(&version), cx);
                        }
                        if let Ok(text) = std::env::var("LOOMFOX_SCREENSHOT_COMMENT") {
                            self.dsc_compose(&text, window, cx);
                        }
                        return;
                    },
                    "spend" => Page::Spend,
                    "skills" => Page::Skills,
                    "connectors" => Page::Connectors,
                    "storefront" => Page::Storefront,
                    "discovery" => Page::Discovery,
                    "activity" => Page::Activity,
                    "archived" => Page::Archived,
                    _ => Page::Home,
                };
                self.go(page, cx);
                // The selected item's answer box, with `LOOMFOX_SCREENSHOT_COMPOSE` typed in.
                if kind == "inbox"
                    && let Ok(text) = std::env::var("LOOMFOX_SCREENSHOT_COMPOSE")
                    && let Some((_, input)) = self.co.ny.input.borrow().clone()
                {
                    input.update(cx, |input, cx| input.set_text(text, window, cx));
                    window.focus(&gpui::Focusable::focus_handle(&input, cx), cx);
                }
            },
        }
    }

    /// Scrolls the Settings page `y` points down, to see a long page in parts.
    pub fn scroll_settings(&mut self, y: f32, cx: &mut Context<Self>) {
        self.ws.scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(-y)));
        cx.notify();
    }

    /// Adds `fox` to the selected project, as "+ Add fox to project" does.
    /// Opens New task for the selected row's project (else the first code project).
    pub fn show_new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self
            .selected_row()
            .map(|row| row.project)
            .or_else(|| self.current_company().and_then(|company| company.code_projects().next().map(|(ix, _)| ix)));
        if let Some(project) = project {
            self.open_new_task(project, window, cx);
        }
    }

    pub fn show_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_project(window, cx);
    }

    /// Opens project `ix`'s menu (its "⋯" only shows on hover, which the checks can't do).
    pub fn show_project_menu(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.projects.menu = Some(ix);
        cx.notify();
    }

    /// Settings at project `ix`, and Move down for it, as its menu would (the checks can't
    /// click menu items in the sidebar).
    pub fn show_project_settings(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_project_settings(ix, window, cx);
    }

    pub fn move_project_down(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.move_project(ix, 1, cx);
    }

    /// Remove Project… for project `ix`, as its menu would.
    pub fn show_remove_project(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_remove_project(ix, window, cx);
    }

    /// Browse folder… with the folder from `LOOMFOX_SCREENSHOT_PICK_FOLDER`.
    pub fn show_add_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse_for_project(window, cx);
    }

    /// Opens Find a company, typing `query` into it when given.
    pub fn show_find_company(&mut self, query: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_company_search(window, cx);
        if let Some(query) = query {
            let query = query.to_string();
            self.company_search.input.update(cx, |input, cx| input.set_text(query, window, cx));
        }
        cx.notify();
    }

    /// Opens the + menu, typing `query` into its search when given.
    pub fn show_menu(&mut self, query: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu(window, cx);
        if let Some(query) = query {
            let query = query.to_string();
            self.menu.search.update(cx, |input, cx| input.set_text(query, window, cx));
        }
        cx.notify();
    }

    /// Companies mode with ⌘K's search open and `query` typed in it.
    pub fn show_company_find(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = COMPANIES_MODE;
        self.open_company_find(window, cx);
        let query = query.to_string();
        self.company_find.input.update(cx, |input, cx| input.set_text(query, window, cx));
        cx.notify();
    }

    /// Opens the submenu of the agent `id`.
    pub fn show_submenu(&mut self, id: &str, cx: &mut Context<Self>) {
        self.menu.submenu = None;
        self.open_submenu_for(id, cx);
    }

    /// Opens the Skills & memories sheet of the fox with this id.
    pub fn show_skills_sheet(&mut self, fox: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_skills_sheet(fox.to_string(), window, cx);
    }

    pub fn show_agent_settings(&mut self, cx: &mut Context<Self>) {
        self.open_agent_settings(cx);
    }

    /// Settings › General (Language).
    pub fn show_general_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_agent_settings(cx);
        self.open_settings_section(crate::shell::pages::settings_page::SettingsSection::General, window, cx);
    }

    /// Settings › Access (`LOOMFOX_SCREENSHOT_SETUP=access`) or Notifications (`notifications`).
    pub fn show_settings_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        use crate::shell::pages::settings_page::SettingsSection;
        let section = match name {
            "notifications" => SettingsSection::Notifications,
            "connectors" => SettingsSection::Connectors,
            // Connectors' Your agents tab: every MCP server Claude Code and Codex have.
            "connectors:agents" => {
                self.mcp.agents_tab = true;
                self.mcp_load(None, false, cx);
                SettingsSection::Connectors
            },
            // `project:<n>`: Settings › the company's nth project.
            _ if name.starts_with("project:") => SettingsSection::Project(name["project:".len()..].parse().unwrap_or(0)),
            _ => SettingsSection::Access,
        };
        self.open_agent_settings(cx);
        self.open_settings_section(section, window, cx);
    }

    /// Settings › Setup.
    pub fn show_setup_settings(&mut self, cx: &mut Context<Self>) {
        self.open_agent_settings(cx);
        self.onboarding.settings_page = true;
    }

    /// The setup flow at the step of kind `kind`: 0 name, 1 company, 2 path, 3 agents, 4 the CEO
    /// (entrepreneur), 5 skills and memory (coder), 8 the phone, 9 done; 6 and 7, the command and the skill,
    /// open on their own.
    pub fn show_setup(&mut self, kind: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_setup(kind, window, cx);
    }

    /// Setup's phone step.
    pub fn show_phone_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_setup(pages::onboarding::PHONE, window, cx);
    }

    /// Tabs in the selected worktree: (title, fox).
    /// One line of what is open, for the click checks.
    /// The session host's ids of this window's terminal tabs.
    #[cfg(feature = "screenshot")]
    pub fn hosted_tabs(&self, cx: &App) -> Vec<u64> {
        self.tab_sets
            .values()
            .flat_map(|set| set.tabs())
            .filter_map(|tab| tab.terminal().and_then(|view| view.read(cx).host_id()))
            .collect()
    }

    /// What each of this window's terminal tabs shows.
    #[cfg(feature = "screenshot")]
    pub fn tab_screens(&self, cx: &App) -> Vec<String> {
        self.tab_sets
            .values()
            .flat_map(|set| set.tabs())
            .filter_map(|tab| tab.terminal().and_then(|view| view.read(cx).screen_text()))
            .collect()
    }

    pub fn ui_state(&self, cx: &App) -> String {
        let selected = self.rows().iter().find(|row| Some(&row.path) == self.selected.as_ref());
        format!(
            "menu={} submenu={:?} settings={} new_fox={} reports={} reports_to={} skills={:?} new_task={} \
             new_project={} merge={} discard={} status_menu={} row={} active={} tabs={:?} activity={} options={} \
             add={} project_menu={:?} remove={} collapsed={} view={:?} panes={:?} focused={} tab_menu={:?} \
             pane_menu={:?} setup={} step={} kind={} skip_confirm={} rc_confirm={} replace_confirm={} setup_page={} \
             setup_done={:?} projects={} tab_sets={} settings_project={:?} ps_trusted={:?} ps_setup={:?} task_note={:?} fronts={:?} bar={:?} fire={:?} org_undo={:?} org_drag={:?} np_source={:?} np_trust={} \
             globe={:?} globe_menu={} gs={:?} company_search={} company_find={} new_globe={:?} setup_detail={:?} user={:?} you_row={:?} group_edit={:?} welcome_company={:?} zero_counts={} nt={:?} tp={} tp_tab={:?} tp_panel={} nc={:?} wf={} mode={} unread={} needs={:?} {} co_page={:?} bots={:?}/{:?}/{:?} profile={} bot_tab={:?} bot_dirty={} bot_leave={:?} ch_thread={:?} portrait_open={} clipboard={:?} bot_card={:?} bot_sheet={:?} bot_draft={:?} web_hidden={:?}",
            self.menu.open,
            self.menu.submenu,
            self.agent_settings.open,
            self.new_fox.open,
            self.new_fox.reports_open,
            self.new_fox.reports_to,
            self.new_fox.skills.iter().collect::<std::collections::BTreeSet<_>>(),
            self.tasks.new_task.open,
            self.tasks.new_project.open,
            self.tasks.merge.open,
            self.tasks.discard.open,
            self.tasks.status_open,
            selected
                .map(|row| match &row.task {
                    Some(task) => format!("task-{}", task.key),
                    None => row.fox.clone().unwrap_or_else(|| "you".into()),
                })
                .unwrap_or_default(),
            self.active_set().map(|set| set.active).unwrap_or_default(),
            self.tab_summary(cx),
            self.activity.showing,
            self.projects.options_open,
            self.projects.add_open,
            self.projects.menu,
            self.projects.remove.open,
            self.company_ui().projects_collapsed,
            self.company_ui().view,
            self.layout()
                .map(|layout| layout
                    .order()
                    .into_iter()
                    .map(|id| layout.panes[&id].tabs.iter().map(|tab| tab.title(cx)).collect::<Vec<_>>())
                    .collect::<Vec<_>>())
                .unwrap_or_default(),
            self.layout().map(|layout| layout.focused).unwrap_or_default(),
            self.panes.tab_menu,
            self.panes.pane_menu,
            self.onboarding.open,
            self.onboarding.step,
            pages::onboarding::STEPS[self.setup_kind()].to_lowercase().replace(' ', "-"),
            self.onboarding.skip_confirm,
            self.onboarding.rc_confirm,
            self.onboarding.replace_confirm.is_some(),
            self.onboarding.settings_page && self.agent_settings.open,
            self.projects.state.setup.as_ref().map(|record| record.outcome.as_str()),
            self.company_view().map(|company| company.projects.len()).unwrap_or_default(),
            self.tab_sets.len(),
            self.projects.settings_project,
            self.projects
                .settings_project
                .and_then(|ix| self.company_view()?.projects.get(ix))
                .map(|project| project.repo.is_some() && !project.hooks_off),
            self.projects.setup_plan,
            self.tasks.error,
            self.active_set()
                .map(|set| {
                    set.tabs
                        .iter()
                        .filter_map(|tab| tab.terminal())
                        .filter_map(|view| {
                            let view = view.read(cx);
                            view.front_agent().map(|spec| (spec.id.clone(), view.status().label()))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            // The tab bar of the selected worktree: each tab's title and the agent its mark shows.
            self.selected
                .as_deref()
                .zip(self.active_set())
                .map(|(path, set)| {
                    set.tabs
                        .iter()
                        .map(|tab| {
                            let mark = match tab.mark(cx) {
                                crate::tabs::Mark::Agent { id, .. } => id,
                                other => format!("{other:?}").to_lowercase(),
                            };
                            (self.tab_bar_title(tab, path, cx), mark)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            self.co.fire.as_ref().map(|sheet| format!("{}>{}", sheet.id, sheet.successor)),
            self.co.org_undo.as_ref().map(|undo| format!("{}:{}>{}:{}s", undo.id, undo.from, undo.to, undo.left)),
            self.co.org_drag,
            self.tasks.new_project.source,
            self.tasks.new_project.trust_hooks,
            data::active_account(),
            self.globe_menu.open,
            (&self.globe_settings.renaming, &self.globe_settings.trash, self.globes.len()),
            self.company_search.open.then(|| (self.company_search.highlight, self.company_search.input.read(cx).text().to_string())).map_or("closed".to_string(), |(row, query)| format!("{row}:{query:?}")),
            self.company_find_state(cx),
            self.new_globe.as_ref().map(|new| new.step),
            self.onboarding.detail,
            self.user_label(),
            self.you_row_label(),
            self.projects.group_edit,
            self.welcome_company_name(cx),
            self.shown_counts().iter().any(|label| pages::onboarding::shows_zero(label)),
            (
                &self.tasks.new_task.fox,
                &self.tasks.new_task.agent,
                self.tasks.new_task.open.then(|| self.new_worktree_branch(cx)),
                // Create from, and the branches it offers.
                self.tasks.new_task.open.then_some((&self.tasks.new_task.base, &self.tasks.new_task.branches)),
            ),
            match (&self.co.page, &self.tp.data) {
                (templates::companies::Page::Task, Some(data)) => data.task.id.clone().unwrap_or_else(|| data.task.key.clone()),
                (templates::companies::Page::Task, None) => "loading".into(),
                _ => "none".into(),
            },
            self.tp.tab,
            self.tp_panel_shown(),
            self.new_co.as_ref().map(|new| new.step),
            self.wf_state(),
            self.mode,
            self.unread_state(),
            self.current_company()
                .map(|company| {
                    let now = loomfox_core::time::now_secs();
                    self.all_needs(company, now, cx).iter().map(|need| self.need_parts(company, need, now).title).collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            self.install_summary(),
            self.co.page,
            self.bots.filter,
            self.bots.group,
            self.bots.search.read(cx).text(),
            self.profile.open,
            self.co.worker_tab,
            self.bot_dirty(cx),
            self.co.bot.leave,
            self.ch.thread,
            self.co.bot.portrait_open,
            cx.read_from_clipboard().and_then(|item| item.text()),
            self.bot_card.card.as_ref().map(|(_, fox)| fox),
            self.bot_card.sheet.as_ref().map(|sheet| &sheet.fox),
            self.co.bot.fox,
            self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::browser).map(|view| view.read(cx).is_suppressed()).collect::<Vec<_>>(),
        )
    }

    /// The count lines on screen around the current company (sidebars, status bar, worker
    /// rows, the first step's companies), for the click checks' "no zero counts".
    pub fn shown_counts(&self) -> Vec<String> {
        let Some(company) = self.current_company() else { return Vec::new() };
        let mut labels: Vec<String> = [code_sidebar_subtitle(company), templates::companies::companies_subtitle(company)]
            .into_iter()
            .flatten()
            .collect();
        if !company.foxes.is_empty() {
            labels.push(format!("All {} bots", company.foxes.len()));
        }
        labels.extend(
            self.companies
                .iter()
                .filter_map(|company| pages::onboarding::company_counts(company.code_projects().count(), company.foxes.len())),
        );
        labels
    }

    /// Reads the folders again now (the screenshot harness's `refresh` step).
    #[cfg(feature = "screenshot")]
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }

    pub fn tab_summary(&self, cx: &App) -> Vec<(String, Option<String>)> {
        self.active_set()
            .map(|set| set.tabs.iter().map(|tab| (tab.title(cx), tab.fox.clone())).collect())
            .unwrap_or_default()
    }
}

impl Shell {
    /// Focuses the Shell when nothing in the window is, so an action dispatched from outside
    /// the window (the menu bar's fox) reaches the Shell's handlers.
    #[cfg(target_os = "macos")]
    pub fn focus_if_unfocused(shell: &gpui::Entity<Self>, window: &mut Window, cx: &mut App) {
        if window.focused(cx).is_none() {
            let root = shell.read(cx).root_focus.clone();
            window.focus(&root, cx);
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("Shell");
        let theme = cx.theme().clone();
        atoms::arrive::next_render();
        self.drawn_at = std::time::Instant::now();
        // The chat drawn below says again which Stops it shows (what Esc stops).
        self.co.esc_stops.get_mut().clear();
        self.co.esc_dm.set(false);
        // What covers the design canvas is said again by what is drawn over it this frame.
        self.ds.canvas.read(cx).begin_covers();
        if self.onboarding.open && std::mem::take(&mut self.onboarding.needs_focus) {
            window.focus(&self.onboarding.focus, cx);
        }
        self.save_layouts(cx);
        self.save_open_sessions(cx);
        self.save_last_place();
        // The design shown has the Designs boxes to itself.
        self.ds_attach(window, cx);
        if std::mem::take(&mut self.refocus) {
            if self.mode == CODE_MODE && self.active_tab().is_some() {
                self.focus_active(window, cx);
            } else {
                window.focus(&self.root_focus, cx);
            }
        }
        // With nothing focused, or a Code tab focused while another mode is drawn, every menu
        // item would be left without a handler (the window's root is above the Shell's). A run's
        // terminal opened over its chat is drawn there, and keeps the keys.
        let answering = self.co.run_terminal.as_ref().is_some_and(|view| gpui::Focusable::focus_handle(view, cx).is_focused(window));
        if window.focused(cx).is_none()
            || (self.mode != CODE_MODE
                && !answering
                && self.tab_sets.values().flat_map(|set| set.tabs()).any(|tab| tab.focus_handle(cx).is_focused(window)))
        {
            window.focus(&self.root_focus, cx);
        }
        self.sync_menus(window, cx);
        self.place_browsers(cx);
        let body = if self.new_globe.is_some() {
            self.new_globe_page(&theme, cx)
        } else if self.new_co.is_some() {
            self.new_company_page(&theme, window, cx)
        } else if self.mode == MARKET_MODE && !self.agent_settings.open {
            self.market_page(&theme, cx)
        } else if self.agent_settings.open && self.companies.is_empty() {
            // Settings (Manage globes… among the ways in) opens from an empty globe too.
            self.settings_page(&theme, cx)
        } else if self.companies.is_empty() {
            // The rail stays, so another globe is a click away.
            let body = match self.active_globe() {
                // Switched to just now: its companies are being read.
                Some(globe) if self.globe_loading.is_some() => self.globe_opening(&globe.name.clone(), globe.hue, &theme, cx),
                Some(globe) => self.empty_globe(&globe.name.clone(), globe.hue, &theme, cx),
                None => {
                    let root = self.root.as_deref().map(display_path).unwrap_or_else(|| "~/loomfox".into());
                    let line = t!("main.reads_companies_from", root = root);
                    empty_state(&t!("main.no_companies"), &line, &theme).into_any_element()
                },
            };
            div().flex_1().min_h_0().flex().child(self.rail(&theme, cx)).child(body).into_any_element()
        } else if self.agent_settings.open {
            // Settings opens over whichever mode you are in and closes back to it; only the top
            // bar (and the menu's own mode items) change the mode.
            self.settings_page(&theme, cx)
        } else if self.mode == COMPANIES_MODE {
            self.companies_mode(&theme, window, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                // The full profile sheet comes first: the dialogs it opens draw over it.
                .children(self.bot_sheet_view(&theme, window, cx))
                .child(self.rail(&theme, cx))
                .when(self.projects.state.view.sidebar, |this| this.child(self.sidebar(&theme, cx)))
                .child(self.main(&theme, cx))
                .when(self.projects.state.view.files_panel, |this| this.child(self.right_panel(&theme, cx)))
                .into_any_element()
        };
        // New company and New globe are the whole page: no status bar or setup card over them.
        let code =
            self.mode == CODE_MODE && !self.companies.is_empty() && self.new_co.is_none() && self.new_globe.is_none();
        let status_bar = self.projects.state.view.status_bar;
        let dialogs = self.menu_dialogs(&theme, window, cx);
        let notices = self.notice_popover(&theme, window, cx);
        let toasts = self.notice_toasts(&theme, code && status_bar, cx);
        let root = self.menu_actions(div().track_focus(&self.root_focus), cx);
        root.size_full()
            .flex()
            .flex_col()
            // Esc closes an open sheet before any box behind it takes the key (it would leave
            // the box, and the next thing typed would go nowhere).
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() && (this.close_sheet_on_escape(window, cx) || this.escape_stops(window, cx)) {
                    cx.stop_propagation();
                }
            }))
            .when(code, |this| {
                this.on_action(cx.listener(|this, _: &NewTerminal, window, cx| this.new_tab(Launch::Shell, window, cx)))
                    .on_action(cx.listener(|this, _: &StartLastAgent, window, cx| this.start_last_agent(window, cx)))
                    .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                        if let Some(active) = this.active_set().map(|set| set.active) {
                            this.close_tab(active, window, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &ActivateTab1, window, cx| this.activate_tab(0, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab2, window, cx| this.activate_tab(1, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab3, window, cx| this.activate_tab(2, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab4, window, cx| this.activate_tab(3, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab5, window, cx| this.activate_tab(4, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab6, window, cx| this.activate_tab(5, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab7, window, cx| this.activate_tab(6, window, cx)))
                    .on_action(cx.listener(|this, _: &ActivateTab8, window, cx| this.activate_tab(7, window, cx)))
                    // ⌘9 is the last tab, as in browsers.
                    .on_action(
                        cx.listener(|this, _: &ActivateTab9, window, cx| this.activate_tab(usize::MAX, window, cx)),
                    )
            })
            .font_family(fonts::SANS)
            .text_sm()
            .bg(theme.background)
            .text_color(theme.foreground)
            .relative()
            .child(self.top_bar(&theme, cx))
            .child(body)
            .when(code && status_bar, |this| {
                let chip = self.update_chip(&theme, cx);
                let setup = self.setup_chip(&theme, cx);
                let restart = self.restart_chip(&theme, cx);
                this.child(
                    self.footer(&theme, cx)
                        .when_some(setup, |footer, chip| footer.child(chip))
                        .when_some(restart, |footer, chip| footer.child(chip))
                        .when_some(chip, |footer, chip| footer.child(chip)),
                )
            })
            // Hire opens over whatever page you're on.
            .when_some(self.hire_onboard(&theme, cx), |this, hire| this.child(hire))
            .children(dialogs)
            .map(|this| match self.update_card(&theme, cx) {
                Some(card) => this.child(card),
                None => this.when_some(self.setup_card(&theme, cx).filter(|_| code), |this, card| this.child(card)),
            })
            .when_some(self.company_find_overlay(&theme, cx), |this, overlay| this.child(overlay))
            .when_some(self.setup_overlay(window.viewport_size().height, &theme, cx), |this, overlay| this.child(overlay))
            .child(self.install_sheet(&theme, cx))
            .children(toasts)
            .children(self.flash_toast(&theme, cx))
            .children(self.add_toast(&theme, cx))
            .children(notices)
    }
}

/// The Code sidebar's line under the company name: its code projects and workers, leaving out
/// what there is none of (None for an empty company).
fn code_sidebar_subtitle(company: &CompanyView) -> Option<String> {
    let projects = company.code_projects().filter(|(_, project)| !project.hidden).count();
    let parts: Vec<String> = [(projects, "sidebar.code_projects"), (company.foxes.len(), "sidebar.agents")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, key)| crate::i18n::count(n, key))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// A task state's shape ([`Glyph`](atoms::glyphs::Glyph)), `size` square, in its colour: the one
/// mapping every surface calls. Working's ring turns and Monitoring's ring pulses, both still
/// under Reduce Motion or where they can't be seen. `id` names the animation.
pub(in crate::shell) fn state_glyph(
    state: &loomfox_core::task_state::TaskState,
    size: f32,
    id: impl Into<SharedString>,
    theme: &crate::tokens::theme::Theme,
    cx: &App,
) -> AnyElement {
    glyph_mark(atoms::glyphs::Glyph::of(state), size, id, theme, cx)
}

/// [`state_glyph`] for a glyph already chosen (a worker's, a session's).
pub(in crate::shell) fn glyph_mark(
    glyph: atoms::glyphs::Glyph,
    size: f32,
    id: impl Into<SharedString>,
    theme: &crate::tokens::theme::Theme,
    cx: &App,
) -> AnyElement {
    use atoms::glyphs::Glyph;
    let color = glyph.color(theme);
    match glyph {
        Glyph::Working => spinner(id.into(), size, color, cx),
        Glyph::Monitoring => pulse(id.into(), size, color, cx),
        still => div().flex_none().size(px(size)).child(svg().data(still.svg()).size(px(size)).text_color(color)).into_any_element(),
    }
}

/// Monitoring: a dot, and a ring that grows from it and fades every 1.8s.
fn pulse(id: SharedString, size: f32, color: Hsla, cx: &App) -> AnyElement {
    use atoms::glyphs::{MONITOR_DOT, MONITOR_RING};
    let ring = || svg().data(MONITOR_RING).absolute().top_0().left_0().size(px(size));
    let ring = if spins(&id, cx) {
        gpui::AnimationExt::with_animation(
            ring(),
            gpui::ElementId::Name(format!("status-pulse-{id}").into()),
            gpui::Animation::new(std::time::Duration::from_millis(1800)).repeat().with_easing(gpui::ease_out_quint()),
            move |ring, delta| {
                let scale = 0.55 + 0.6 * delta;
                ring.with_transformation(gpui::Transformation::scale(gpui::size(scale, scale))).text_color(color.opacity(1.0 - delta))
            },
        )
        .into_any_element()
    } else {
        ring().text_color(color).into_any_element()
    };
    div()
        .flex_none()
        .relative()
        .size(px(size))
        .on_children_prepainted(move |bounds, window, _| {
            if let Some(bounds) = bounds.first() {
                spin_seen(id.clone(), *bounds, window);
            }
        })
        .child(svg().data(MONITOR_DOT).size(px(size)).text_color(color))
        .child(ring)
        .into_any_element()
}

/// The turning ring: a quarter open, once every 0.9s, held still where it can't be seen (see
/// [`spins`]).
fn spinner(id: SharedString, size: f32, color: Hsla, cx: &App) -> AnyElement {
    let glyph = || icon(LOADER_CIRCLE).size(px(size)).text_color(color);
    let ring = if spins(&id, cx) {
        gpui::AnimationExt::with_animation(
            glyph(),
            gpui::ElementId::Name(format!("status-spin-{id}").into()),
            gpui::Animation::new(std::time::Duration::from_millis(900)).repeat(),
            |glyph, delta| glyph.with_transformation(gpui::Transformation::rotate(gpui::percentage(delta))),
        )
        .into_any_element()
    } else {
        glyph().into_any_element()
    };
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .on_children_prepainted(move |bounds, window, _| {
            if let Some(bounds) = bounds.first() {
                spin_seen(id.clone(), *bounds, window);
            }
        })
        .child(ring)
        .into_any_element()
}

fn status_color(status: SessionStatus) -> Hsla {
    match status {
        SessionStatus::NeedsYou => brand::fox_orange(),
        SessionStatus::Failed => brand::failed(),
        SessionStatus::Working => brand::working(),
        SessionStatus::Ready => brand::ready(),
        SessionStatus::Idle => brand::idle(),
    }
}

thread_local! {
    /// Spinners by id: whether each was on screen in a focused window at the last frame. Only
    /// those turn; the rest draw a still ring until they are seen again.
    static SPIN_SEEN: std::cell::RefCell<HashMap<SharedString, bool>> = std::cell::RefCell::default();
}

/// Whether a spinner turns: on screen at the last frame (in no clipped-away scroll row or
/// collapsed card), its window focused, and motion allowed. A spinner never drawn yet turns.
fn spins(id: &SharedString, cx: &App) -> bool {
    !motion::reduced(cx) && SPIN_SEEN.with(|seen| seen.borrow().get(id).copied().unwrap_or(true))
}

/// Records where spinner `id` was drawn; a change redraws the window so it starts or stops.
fn spin_seen(id: SharedString, bounds: Bounds<Pixels>, window: &mut Window) {
    let screen = Bounds::new(point(px(0.0), px(0.0)), window.viewport_size());
    // Screenshot windows are never focused; their spinners turn as a focused one's would.
    let active = cfg!(feature = "screenshot") || window.is_window_active();
    let seen = spin_visible(active, window.content_mask().bounds, screen, bounds);
    let changed = SPIN_SEEN.with(|map| map.borrow_mut().insert(id, seen) != Some(seen));
    if changed {
        window.refresh();
    }
}

/// Whether a spinner at `bounds` can be seen: its window focused, and inside both the clip of
/// what holds it (a scrolled list, a closed card) and the window.
fn spin_visible(active: bool, mask: Bounds<Pixels>, screen: Bounds<Pixels>, bounds: Bounds<Pixels>) -> bool {
    active && mask.intersects(&bounds) && screen.intersects(&bounds)
}

/// A session's status as the tabs and the sidebar draw it: a spinning ring while working, a
/// check circle when done, a question when it needs you, a red dot when it failed, a dim dot
/// when idle. `id` names the spinner's animation, so give each one its own. Under Reduce
/// Motion, off screen or in a window in the background the ring holds still.
fn status_icon(status: SessionStatus, id: impl Into<SharedString>, cx: &App) -> AnyElement {
    const SIZE: f32 = 12.0;
    let id: SharedString = id.into();
    let color = status_color(status);
    let glyph = |name| icon(name).size(px(SIZE)).text_color(color);
    let dot = |size: f32| {
        div().flex_none().size(px(SIZE)).flex().items_center().justify_center().child(div().size(px(size)).rounded_full().bg(color))
    };
    let shape = match status {
        // The task states' shapes where a session's status is one of them.
        SessionStatus::Working => spinner(id, SIZE, color, cx),
        SessionStatus::NeedsYou => svg().data(atoms::glyphs::Glyph::NeedsYou.svg()).size(px(SIZE)).text_color(color).into_any_element(),
        SessionStatus::Failed => svg().data(atoms::glyphs::Glyph::Failed.svg()).size(px(SIZE)).text_color(color).into_any_element(),
        SessionStatus::Ready => glyph(CIRCLE_CHECK).into_any_element(),
        SessionStatus::Idle => dot(6.0).opacity(0.7).into_any_element(),
    };
    div().flex_none().size(px(SIZE)).flex().items_center().justify_center().child(shape).into_any_element()
}

/// The tab's mark: an icon for its kind, the agent's letter tile for agents.
fn tab_mark(mark: &Mark, theme: &Theme) -> Div {
    let glyph = match mark {
        Mark::Agent { id, name } => return organisms::menu::agent_mark(id, name, 16.0),
        Mark::Shell => SQUARE_TERMINAL,
        Mark::Markdown => FILE_TEXT,
        Mark::File => FILE_CODE,
        Mark::Mobile => SMARTPHONE,
        Mark::Browser => GLOBE,
        Mark::Design => DIAMOND,
    };
    div().flex_none().child(icon(glyph).size(px(14.0)).text_color(theme.muted_foreground))
}

/// What the + menu's quick row opens besides a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewTabKind {
    Browser,
    Markdown,
    Mobile,
}

pub(crate) fn display_path(path: &Path) -> String {
    // A task's checkout folder is an implementation detail: shown as "…".
    let text = path
        .iter()
        .map(|part| if part == "worktrees" { std::ffi::OsStr::new("…") } else { part })
        .collect::<PathBuf>()
        .display()
        .to_string();
    match loomfox_core::platform::home().map(std::ffi::OsString::into_string) {
        Some(Ok(home)) if text.starts_with(&home) => format!("~{}", &text[home.len()..]),
        _ => text,
    }
}

impl Shell {
    /// Keeps where the window is, for the next launch to open it there.
    pub fn remember_window(&mut self, saved: crate::window_state::SavedWindow) {
        self.window_save = None;
        if self.projects.state.window != Some(saved) {
            self.projects.state.window = Some(saved);
            self.projects.state.save();
        }
    }
}

/// Takes `--mcp-config <config>` out of a launch's arguments: it starts without those servers.
fn strip_mcp_config(args: &mut Vec<String>, config: &std::path::Path) {
    let config = config.to_string_lossy();
    if let Some(at) = args.windows(2).position(|pair| pair[0] == "--mcp-config" && pair[1] == config) {
        args.drain(at..at + 2);
    }
}

#[cfg(test)]
mod strip_tests {
    #[test]
    fn a_tab_without_its_record_starts_without_its_connectors_file() {
        let mut args: Vec<String> = ["--model", "x", "--mcp-config", "/s/mcp-a.json", "--strict-mcp-config"].iter().map(|arg| arg.to_string()).collect();
        super::strip_mcp_config(&mut args, std::path::Path::new("/s/mcp-a.json"));
        assert_eq!(args, ["--model", "x", "--strict-mcp-config"]);
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[test]
    fn a_timed_refresh_that_read_nothing_new_does_not_redraw() {
        assert!(!refresh_redraws(false, false, Duration::ZERO));
        assert!(!refresh_redraws(false, false, CLOCK_REDRAW - Duration::from_millis(1)));
    }

    #[test]
    fn a_refresh_redraws_for_a_change_an_ask_or_the_clock() {
        assert!(refresh_redraws(false, true, Duration::ZERO), "what it read differs");
        assert!(refresh_redraws(true, false, Duration::ZERO), "a change seen or a session ending asked");
        assert!(refresh_redraws(false, false, CLOCK_REDRAW), "\"3m ago\" moves on");
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    use pages::onboarding::SetupPath;

    #[test]
    fn the_mode_you_left_in_is_the_mode_it_opens_in() {
        for path in [None, Some(SetupPath::Entrepreneur), Some(SetupPath::Coder)] {
            assert_eq!(launch_mode(Some("code"), path), CODE_MODE, "the setup path never overrides it");
            assert_eq!(launch_mode(Some("companies"), path), COMPANIES_MODE);
        }
    }

    #[test]
    fn the_first_launch_uses_the_setup_path() {
        assert_eq!(launch_mode(None, Some(SetupPath::Entrepreneur)), COMPANIES_MODE);
        assert_eq!(launch_mode(None, Some(SetupPath::Coder)), CODE_MODE);
        assert_eq!(launch_mode(None, None), CODE_MODE, "no path, no last mode: Code");
        assert_eq!(launch_mode(Some("market"), None), CODE_MODE, "an unknown value counts as none");
    }

    /// Opening is decided by `launch_mode` alone: Needs you items, toasts, banners and access
    /// requests that are pending at launch are not inputs to it, and `Shell::new` assigns the
    /// mode only from it.
    #[test]
    fn nothing_but_launch_mode_sets_the_mode_while_opening() {
        let source = include_str!("shell.rs");
        let new = source.split("pub fn new(").nth(1).unwrap().split("\n    }\n").next().unwrap();
        assert_eq!(new.matches(".mode = ").count(), 1, "Shell::new sets the mode once, from launch_mode");
        assert!(new.contains("shell.mode = launch_mode("));
    }
}

#[cfg(test)]
mod cached_views;

#[cfg(test)]
mod window_buttons {
    use super::*;
    use gpui::TestAppContext;

    /// The setup flow is drawn over the whole window, top bar included, so its wordmark starts
    /// right of the window's buttons instead of under them.
    #[gpui::test]
    fn the_setup_bar_starts_right_of_the_window_buttons(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        std::fs::create_dir_all(&root).unwrap();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        shell.update_in(cx, |shell, _, cx| {
            shell.onboarding.open = true;
            cx.notify();
        });
        cx.run_until_parked();
        let mark = cx.debug_bounds("setup-wordmark").expect("the setup bar's wordmark");
        assert!(mark.left() >= px(WINDOW_BUTTONS_END), "under the window's buttons: {mark:?}");
    }

    /// Hire is drawn over the whole window too: in the smallest window its card still starts
    /// below the top bar's height, clear of the window's buttons.
    #[gpui::test]
    fn the_hire_card_starts_below_the_window_buttons(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/kitsune");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Kitsune Studio\"\n").unwrap();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1000.0), px(600.0)));
        shell.update_in(cx, |shell, window, cx| {
            shell.set_mode(COMPANIES_MODE, window, cx);
            shell.open_hire(None, window, cx);
        });
        cx.run_until_parked();
        let card = cx.debug_bounds("onboard-card").expect("the Hire card");
        assert!(card.top() >= px(templates::code_mode::CODE_TOP_BAR), "under the window's buttons: {card:?}");
    }
}
