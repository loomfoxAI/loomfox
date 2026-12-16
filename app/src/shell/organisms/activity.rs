//! The bell opens Activity in the sidebar, as Orca's does: one live row per agent tab, with its
//! status, its last message, whether it is unread and when it last changed. Its options menu
//! (filters, Group by, Compact mode, search, Mark all read, Clear completed) and each row's
//! menu follow Orca's. Events come from what the app already watches (each tab's session
//! status, exit and bell, task statuses as they are read, the Merge dialog's result); they
//! mark rows unread and post the system notifications Settings › Notifications allows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, ClipboardItem, Context, Entity, EntityId, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_agents::SessionStatus;
use loomfox_core::task::TaskStatus;

use crate::activity::{self, Badge, Event, Filter, Kind, Log, Notice, Thread};
use crate::data::CompanyView;
use crate::panes::PaneId;
use crate::shell::Shell;
use crate::shell::organisms::terminal_view::{Launch, TerminalView};
use crate::tokens::brand;
use crate::shell::organisms::code_sidebar::head_button;
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::{CHEVRON_LEFT, ELLIPSIS, FOLDER_PLUS, SEARCH, icon};
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::{Align, Side};
use crate::ui::tooltip::Tooltip;
use crate::ui_state::ActivityOptions;

pub(in crate::shell) struct ActivityUi {
    /// The sidebar shows Activity instead of the projects.
    pub showing: bool,
    pub log: Log,
    pub filter: Filter,
    /// Each tab's last seen status; a tab seen for the first time only seeds it, so sessions
    /// restored at startup don't fill the inbox.
    pub seen: HashMap<EntityId, (SessionStatus, bool)>,
    /// When each tab's status last changed (Unix seconds): its row's time.
    pub changed: HashMap<EntityId, i64>,
    /// Show search's box.
    pub search: Entity<TextInput>,
    /// The row whose menu is open, by [`Thread::key`].
    pub menu: Option<String>,
    /// The Dock's count as last set, so it is set only when it changes.
    pub dock: Option<Option<usize>>,
}

impl ActivityUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            showing: false,
            log: Log::load(),
            filter: Filter::All,
            seen: HashMap::new(),
            changed: HashMap::new(),
            search: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("activity.filter_placeholder"))),
            menu: None,
            dock: None,
        }
    }
}

/// A row's key: its session file (which outlives the app), else the tab.
fn thread_key(view: &TerminalView, path: &Path, id: EntityId) -> String {
    match view.session_path() {
        Some(session) => session.to_string_lossy().to_string(),
        None => format!("{}#tab-{}", path.display(), id.as_u64()),
    }
}

/// The agent a tab is: its own, or the one running in front in a shell.
fn tab_agent(view: &TerminalView) -> Option<(String, String)> {
    match view.launch() {
        Launch::Agent(spec) => Some((spec.id.clone(), spec.name.clone())),
        Launch::Shell => view.front_agent().map(|spec| (spec.id.clone(), spec.name.clone())),
    }
}

impl Shell {
    fn company_path_key(&self) -> String {
        self.current_company().map(|company| company.path.to_string_lossy().to_string()).unwrap_or_default()
    }

    pub(in crate::shell) fn toggle_activity(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.activity.showing = !self.activity.showing;
        cx.notify();
    }

    /// Every agent tab as a row: the current company's (`only_current`), or every company's.
    /// A shell at its prompt is no agent and isn't listed.
    pub(in crate::shell) fn threads(&self, only_current: bool, cx: &App) -> Vec<Thread> {
        let mut out = Vec::new();
        for (path, layout) in &self.tab_sets {
            let has = |company: &&CompanyView| company.rows.iter().any(|row| &row.path == path);
            let company = if only_current { self.current_company().filter(has) } else { self.companies.iter().find(has) };
            let Some(company) = company else { continue };
            let row = company.rows.iter().find(|row| &row.path == path);
            let project = row.and_then(|row| company.projects.get(row.project));
            let worktree = match row.map(|row| (&row.task, &row.fox, row)) {
                Some((Some(task), _, _)) => task.title.clone(),
                Some((None, Some(fox), _)) => company.fox_name(fox),
                Some((None, None, row)) => row.label.clone(),
                None => path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default(),
            };
            for tab in layout.tabs() {
                let Some(entity) = tab.terminal() else { continue };
                let view = entity.read(cx);
                let status = view.status();
                let agent = tab_agent(view);
                if view.is_one_off() || (agent.is_none() && status == SessionStatus::Idle) {
                    continue;
                }
                let (agent_id, agent) = agent.unwrap_or_else(|| ("shell".into(), t!("session.terminal").into()));
                let id = entity.entity_id();
                let key = thread_key(view, path, id);
                let latest = self.activity.log.latest(&key, path);
                let run_title = view.session_path().and_then(|session| company.runs.get(session)).and_then(|run| run.title.clone());
                let title = crate::shell::organisms::agent_cards::session_title(view, run_title.as_deref(), tab.name.as_deref(), path);
                let detail = view
                    .status_detail()
                    .filter(|detail| status == SessionStatus::NeedsYou && !detail.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| latest.map(|event| event.text.clone()))
                    .unwrap_or_else(|| match status {
                        SessionStatus::NeedsYou => t!("activity.needs_you", who = agent).into(),
                        SessionStatus::Failed => t!("activity.failed", who = agent).into(),
                        SessionStatus::Working => t!("activity.working", who = agent).into(),
                        SessionStatus::Ready => t!("activity.finished", who = agent).into(),
                        SessionStatus::Idle => t!("activity.idle", who = agent).into(),
                    });
                let at = [latest.map(|event| event.at), self.activity.changed.get(&id).copied(), Some(view.opened() as i64)]
                    .into_iter()
                    .flatten()
                    .max()
                    .unwrap_or_default();
                out.push(Thread {
                    unread: self.activity.log.thread_unread(&key, path),
                    key,
                    path: path.clone(),
                    project: project.map(|project| project.name.clone()).unwrap_or_default(),
                    project_id: project.map(|project| project.id.clone()).unwrap_or_default(),
                    worktree: worktree.clone(),
                    agent_id,
                    agent,
                    title,
                    status,
                    detail,
                    at,
                });
            }
        }
        out
    }

    /// The bell's counts for the current company.
    pub(in crate::shell) fn activity_badge(&self, cx: &App) -> Badge {
        Badge::of(&self.threads(true, cx))
    }

    /// Logs an event for the row at `path` (`thread`: the agent's row; none for the worktree).
    pub(in crate::shell) fn log_activity(&mut self, path: &Path, kind: Kind, text: String, agent: Option<String>, thread: Option<String>) {
        // The company the folder is in: tabs of every company are watched, not only the one shown.
        let company = self.companies.iter().find(|company| company.rows.iter().any(|row| row.path == path));
        let Some(company) = company.or_else(|| self.current_company()) else { return };
        let row = company.rows.iter().find(|row| row.path == path);
        let project = row
            .and_then(|row| company.projects.get(row.project))
            .map(|project| project.name.clone())
            .unwrap_or_default();
        let event = Event {
            id: 0,
            at: 0,
            kind,
            company: company.path.to_string_lossy().to_string(),
            path: path.to_path_buf(),
            project,
            task: row.and_then(|row| row.task.as_ref()).map(|task| task.title.clone()),
            fox: row.and_then(|row| row.fox.clone()),
            agent,
            text,
            read: false,
            thread,
        };
        self.activity.log.push(event);
        self.activity.log.save();
    }

    /// Compares every tab's status with the last seen one and logs what changed (an agent that
    /// needs you, one that finished its turn, one that failed), posts the notifications
    /// allowed, drains each tab's bell and has the top bar look again (its Dock count too: see
    /// `notify_center.rs`). Runs on the poll's tick and
    /// whenever a tab announces a status change.
    pub(in crate::shell) fn watch_sessions(&mut self, cx: &mut Context<Self>) {
        let mut found = Vec::new();
        for (path, set) in &self.tab_sets {
            for tab in set.tabs() {
                let Some(entity) = tab.terminal() else { continue };
                let view = entity.read(cx);
                found.push((
                    entity.clone(),
                    path.clone(),
                    view.status(),
                    view.exit(),
                    tab_agent(view).map(|(_, name)| name),
                    view.status_detail().map(str::to_string),
                    view.failed_exit_code(),
                    thread_key(view, path, entity.entity_id()),
                ));
            }
        }
        let now = activity::now();
        let mut events = Vec::new();
        let mut bells = Vec::new();
        let mut live = std::collections::HashSet::new();
        for (entity, path, status, exit, agent, detail, code, key) in found {
            let id = entity.entity_id();
            live.insert(id);
            let rang = entity.update(cx, |view, _| view.take_bell());
            let Some((before, exited)) = self.activity.seen.insert(id, (status, exit.is_some())) else {
                // Seen for the first time: a bell replayed with it doesn't count.
                self.activity.changed.insert(id, now);
                continue;
            };
            let who = agent.clone().unwrap_or_else(|| t!("activity.the_shell").into());
            if rang {
                bells.push((path.clone(), key.clone(), id, t!("activity.rang_bell", who = who).to_string()));
            }
            if before == status && exited == exit.is_some() {
                continue;
            }
            self.activity.changed.insert(id, now);
            match (status, exit) {
                // Exit 0 reads as Ready, any other end as Failed.
                (SessionStatus::Failed, Some(code)) if !exited => {
                    let how = code.map(|code| String::from(t!("activity.exit_code", code = code))).unwrap_or_else(|| t!("activity.a_signal").into());
                    events.push((path, Kind::Failed, t!("activity.ended_with", who = who, how = how).into(), agent, key, id));
                },
                // An agent's turn failed while it runs on (or one in front of a shell left).
                (SessionStatus::Failed, None) if agent.is_some() && before != SessionStatus::Failed => {
                    let text = match code {
                        Some(code) => t!("activity.failed_exit", who = who, code = code).into(),
                        None => t!("activity.turn_failed", who = who).into(),
                    };
                    events.push((path, Kind::Failed, text, agent, key, id));
                },
                (SessionStatus::NeedsYou, None) if agent.is_some() => {
                    let text = detail.filter(|detail| !detail.trim().is_empty()).unwrap_or(t!("activity.needs_you", who = who).into());
                    events.push((path, Kind::NeedsYou, text, agent, key, id));
                },
                (SessionStatus::Ready, None) if agent.is_some() && before == SessionStatus::Working => {
                    let changes = self.git.get(&path).map(|status| status.changed).unwrap_or(0);
                    let text = match changes {
                        0 => t!("activity.finished", who = who).into(),
                        1 => t!("activity.finished_one_file", who = who).into(),
                        n => t!("activity.finished_n_files", who = who, count = n).into(),
                    };
                    events.push((path, Kind::Finished, text, agent, key, id));
                },
                _ => {},
            }
        }
        // Closed tabs are forgotten (closing is never an event).
        self.activity.seen.retain(|id, _| live.contains(id));
        self.activity.changed.retain(|id, _| live.contains(id));
        let changed = !events.is_empty();
        let mut sounds = Vec::new();
        for (path, kind, text, agent, key, id) in events {
            let notice = match kind {
                Kind::NeedsYou => Notice::NeedsInput,
                Kind::Failed => Notice::Failed,
                _ => Notice::Complete,
            };
            let body = format!("{}: {text}", self.worktree_name(&path));
            // A session the companies know asks through the top bar's notifications, and a
            // task's session fails through its task: posted there, once.
            let covered = matches!(notice, Notice::NeedsInput | Notice::Failed)
                && self.notices_cover(Path::new(&key), notice == Notice::NeedsInput);
            if !covered && self.post_notice(notice, &key, &body, &path, id, cx) {
                sounds.push(notice);
            }
            self.log_activity(&path, kind, text, agent, Some(key));
        }
        for (path, key, id, text) in bells {
            let body = format!("{}: {text}", self.worktree_name(&path));
            self.post_notice(Notice::Bell, &format!("{key}#bell"), &body, &path, id, cx);
        }
        self.play_notice_sounds(&sounds);
        // A live session's state feeds Needs you without a reload: the top bar looks again.
        self.sync_notices(cx);
        if changed {
            cx.notify();
        }
    }

    /// A worktree's name in a notification: its task, its worker, or its folder.
    fn worktree_name(&self, path: &Path) -> String {
        let company = self.companies.iter().find(|company| company.rows.iter().any(|row| row.path == path));
        let row = company.and_then(|company| company.rows.iter().find(|row| row.path == path).map(|row| (company, row)));
        match row {
            Some((_, row)) if row.task.is_some() => row.task.as_ref().map(|task| task.title.clone()).unwrap_or_default(),
            Some((company, row)) if row.fox.is_some() => company.fox_name(row.fox.as_deref().unwrap_or_default()),
            Some((company, row)) => {
                let project = company.projects.get(row.project).map(|project| project.name.clone()).unwrap_or_default();
                format!("{project} · {}", row.label)
            },
            None => path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default(),
        }
    }

    /// Tasks that moved to Review since the last read (by the CLI, an agent or the app): an
    /// unread event for every agent in that worktree.
    pub(in crate::shell) fn note_reviews(&mut self, before: &[CompanyView]) {
        let Some(company) = self.current_company() else { return };
        let Some(old) = before.iter().find(|old| old.path == company.path) else { return };
        let moved: Vec<(PathBuf, String)> = company
            .rows
            .iter()
            .filter_map(|row| {
                let task = row.task.as_ref()?;
                let was = old.rows.iter().filter_map(|old| old.task.as_ref().filter(|_| old.project == row.project));
                let was = was.into_iter().find(|old| old.key == task.key)?;
                (task.status == TaskStatus::Review && was.status != TaskStatus::Review)
                    .then(|| (row.path.clone(), String::from(t!("activity.ready_for_review", title = task.title))))
            })
            .collect();
        for (path, text) in moved {
            self.log_activity(&path, Kind::Review, text, None, None);
        }
    }

    /// Where row `key` is now: its worktree, pane and place in the pane.
    fn find_thread(&self, key: &str, cx: &App) -> Option<(PathBuf, PaneId, usize)> {
        self.tab_sets.iter().find_map(|(path, layout)| {
            layout.order().into_iter().find_map(|pane| {
                let tabs = &layout.pane(pane)?.tabs;
                tabs.iter().position(|tab| {
                    tab.terminal().is_some_and(|entity| thread_key(entity.read(cx), path, entity.entity_id()) == key)
                })
                .map(|ix| (path.clone(), pane, ix))
            })
        })
    }

    /// A row's click (and Open): its worktree and tab, read.
    fn open_thread(&mut self, thread: &Thread, window: &mut Window, cx: &mut Context<Self>) {
        self.activity.menu = None;
        self.activity.log.mark_thread_read(&thread.key, &thread.path);
        self.activity.log.save();
        if let Some((path, pane, ix)) = self.find_thread(&thread.key, cx) {
            self.select_worktree(Some(path), window, cx);
            self.activate_in(pane, ix, window, cx);
        }
        cx.notify();
    }
    /// Activity's header: Back to Projects, its title, the bell (pressed) and Add project.
    pub(in crate::shell) fn activity_header(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let add = self.add_project_menu(
            probed(
                "hdr-addproject",
                head_button("add-project-button", false).child(icon(FOLDER_PLUS).size(px(16.0)).text_color(theme.muted_foreground)),
            ),
            cx,
        );
        div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(8.0))
            .pr(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(probed(
                        "activity-back",
                        Tooltip::new("activity-back-tip", t!("sidebar.back_to_projects")).trigger(
                            head_button("activity-back", false)
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_activity(window, cx)))
                                .child(icon(CHEVRON_LEFT).size(px(16.0)).text_color(theme.foreground)),
                        ),
                    ))
                    .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(t!("activity.title"))),
            )
            .child(div().flex().gap(px(2.0)).child(self.notify_bell(theme, cx)).child(add))
            .into_any_element()
    }

    /// Activity's body: the filter, the projects with agents here, the state chips, a card per
    /// agent, then Mark all read and Clear done.
    pub(in crate::shell) fn activity_body(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let filter = self.activity.filter;
        let options = self.company_ui().activity;
        let query = self.activity.search.read(cx).text().to_string();
        let threads = self.threads(true, cx);
        let mut out = Vec::new();
        // The filter: a project, a bot or a task, as typed.
        out.push(
            div()
                .mx(px(2.0))
                .mb(px(8.0))
                .px(px(8.0))
                .h(px(32.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
                .child(crate::shell::templates::companies::probed_wide(
                    "activity-search",
                    div().w_full().min_w_0().text_sm().child(self.activity.search.clone()),
                ))
                .into_any_element(),
        );
        // Projects with agents here, each with its count; a click keeps to it.
        let picked = options.projects.first().cloned();
        let everywhere = ActivityOptions { projects: Vec::new(), ..options.clone() };
        let in_any = activity::visible(&threads, Filter::All, &everywhere, &query, &self.activity.log);
        let mut projects: Vec<(String, String, usize)> = Vec::new();
        if let Some(company) = self.current_company() {
            for project in company.projects.iter().filter(|project| !project.hidden) {
                let here = in_any.iter().filter(|thread| thread.project_id == project.id).count();
                if here > 0 || picked.as_deref() == Some(project.id.as_str()) {
                    projects.push((project.id.clone(), project.name.clone(), here));
                }
            }
        }
        if !projects.is_empty() {
            out.push(
                div()
                    .mx(px(2.0))
                    .mb(px(10.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .text_xs()
                    .child(div().mr(px(2.0)).text_color(theme.muted_foreground).child(t!("sidebar.projects")))
                    .children(projects.into_iter().enumerate().map(|(ix, (id, name, count))| {
                        let on = picked.as_deref() == Some(id.as_str());
                        probed(
                            format!("activity-project-{id}{}", if on { "-on" } else { "" }),
                            div()
                                .id(("activity-project", ix))
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .border_1()
                                .font_features(crate::tokens::fonts::numeric())
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .border_color(if on { brand::fox_orange().opacity(0.55) } else { theme.border })
                                .when(on, |this| this.bg(gpui::rgb(0x1f1610)).text_color(brand::cream()))
                                .when(!on, |this| this.text_color(theme.muted_foreground))
                                .hover(|style| style.text_color(theme.foreground))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let id = id.clone();
                                    this.update_company_ui(
                                        move |ui| ui.activity.projects = if on { Vec::new() } else { vec![id] },
                                        cx,
                                    )
                                }))
                                .child(format!("{name} {count}")),
                        )
                    }))
                    .into_any_element(),
            );
        }
        // The state chips: All with its count, then each state's shape and count (an empty one
        // hides).
        let chips = Filter::ALL.into_iter().filter_map(|choice| {
            let count = activity::visible(&threads, choice, &options, &query, &self.activity.log).len();
            if count == 0 && choice != Filter::All {
                return None;
            }
            let on = choice == filter;
            let glyph = crate::shell::atoms::glyphs::Glyph::of_filter(choice);
            Some(probed(
                format!("activity-filter-{}", choice.label().to_lowercase().replace(' ', "-")),
                div()
                    .id(("activity-filter", choice as usize))
                    .px(px(9.0))
                    .py(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded_full()
                    .border_1()
                    .text_xs()
                    .cursor_pointer()
                    .when(on, |this| this.bg(theme.foreground).border_color(theme.foreground).text_color(theme.background).font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |this| this.border_color(theme.border).text_color(theme.muted_foreground))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activity.filter = choice;
                        cx.notify();
                    }))
                    .children(glyph.map(|glyph| crate::shell::glyph_mark(glyph, 13.0, format!("activity-chip-{}", choice as usize), theme, cx)))
                    .when(glyph.is_none(), |this| this.child(choice.text()))
                    .child(count.to_string()),
            ))
        });
        out.push(div().mx(px(2.0)).mb(px(10.0)).flex().flex_wrap().gap(px(4.0)).children(chips).into_any_element());
        let shown = activity::visible(&threads, filter, &options, &query, &self.activity.log);
        if shown.is_empty() {
            let nothing = filter == Filter::All && !options.unread_only && options.projects.is_empty() && query.trim().is_empty();
            out.push(
                div()
                    .px_2()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(if nothing {
                        t!("activity.caught_up")
                    } else {
                        t!("activity.no_matching")
                    }))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        t!("activity.empty_help"),
                    ))
                    .into_any_element(),
            );
        } else {
            let now = activity::now();
            let cards: Vec<AnyElement> = activity::group(shown, options.group)
                .into_iter()
                .flat_map(|(_, threads)| threads)
                .enumerate()
                .map(|(n, thread)| self.activity_row(n, thread, now, theme, cx))
                .collect();
            out.push(div().w_full().min_w_0().flex().flex_col().gap(px(6.0)).children(cards).into_any_element());
        }
        // Mark all read, Clear done.
        let foot = |id: &'static str, label: std::borrow::Cow<'static, str>| {
            div()
                .id(id)
                .px(px(11.0))
                .py(px(5.0))
                .rounded_full()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|style| style.text_color(theme.foreground).bg(brand::panel_raised()))
                .child(label)
        };
        out.push(
            div()
                .mt(px(12.0))
                .pt(px(10.0))
                .px(px(2.0))
                .flex()
                .gap(px(4.0))
                .border_t_1()
                .border_color(gpui::rgb(0x232326))
                .child(probed(
                    "activity-mark-read",
                    foot("activity-mark-read", t!("activity.mark_all_read")).on_click(cx.listener(|this, _, _, cx| {
                        let company = this.company_path_key();
                        for thread in this.threads(true, cx) {
                            this.activity.log.mark_thread_read(&thread.key, &thread.path);
                        }
                        this.activity.log.mark_all_read(&company);
                        this.activity.log.save();
                        cx.notify();
                    })),
                ))
                .child(probed(
                    "activity-clear-done",
                    foot("activity-clear-done", t!("activity.clear_done")).on_click(cx.listener(|this, _, _, cx| {
                        for thread in this.threads(true, cx).iter().filter(|thread| activity::completed(thread)) {
                            this.activity.log.clear_thread(&thread.key, &thread.path, thread.at);
                        }
                        this.activity.log.save();
                        cx.notify();
                    })),
                ))
                .into_any_element(),
        );
        out
    }

    /// An agent's card: its state, title and when; its last message; its bot, project and
    /// branch; and what you can do now (open its terminal, review). One that needs you shows
    /// only its state and title: clicking opens its terminal, where the question is answered.
    /// Right-click (or ⋯) opens its menu.
    fn activity_row(&self, n: usize, thread: Thread, now: i64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let unread = thread.unread;
        let menu_open = self.activity.menu.as_deref() == Some(thread.key.as_str());
        let selected = self.selected.as_ref() == Some(&thread.path);
        let open = thread.clone();
        let right = thread.key.clone();
        let run = self
            .task_run(&thread.path)
            .filter(|run| run.file.to_string_lossy() == thread.key)
            .filter(|_| matches!(thread.status, SessionStatus::Ready | SessionStatus::Idle));
        let glyph = match run {
            Some(run) => crate::shell::atoms::glyphs::Glyph::of(&run.state),
            None => crate::shell::atoms::glyphs::Glyph::of_status(thread.status),
        };
        // Where it runs: its bot's face, the project and the branch.
        let company = self.current_company();
        let row = company.and_then(|company| company.rows.iter().find(|row| row.path == thread.path));
        let face = match (company, row.and_then(|row| row.fox.as_deref())) {
            (Some(company), Some(fox)) => {
                let profile = company.profile(fox);
                crate::shell::molecules::foxes::fox_badge(&company.fox_name(fox), profile.and_then(|p| p.portrait.as_ref()), 16.0)
            },
            _ => self.user_avatar(16.0, theme),
        };
        let branch = self
            .git
            .get(&thread.path)
            .and_then(|status| status.branch.clone())
            .or_else(|| row.map(|row| row.label.clone()))
            .unwrap_or_default();
        let place = if branch.is_empty() { thread.project.clone() } else { format!("{} · {branch}", thread.project) };
        let head = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(7.0))
            .min_w_0()
            .child(probed(format!("activity-pill-{n}-{}", glyph.name()), crate::shell::glyph_mark(glyph, 14.0, format!("activity-{n}"), theme, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(brand::cream())
                    .child(thread.title.clone()),
            )
            .when(unread, |this| this.child(probed(format!("activity-unread-{n}"), div())))
            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(activity::ago(thread.at, now)))
            .child(self.activity_row_menu(n, &thread, menu_open, theme, cx));
        // What you can do now.
        let button = |id: &'static str, label: std::borrow::Cow<'static, str>, primary: bool| {
            div()
                .id((id, n))
                .px(px(11.0))
                .py(px(5.0))
                .rounded_full()
                .border_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(primary, |this| this.bg(theme.foreground).border_color(theme.foreground).text_color(theme.background))
                .when(!primary, |this| this.border_color(theme.border).text_color(theme.foreground).hover(|s| s.bg(brand::panel_raised())))
                .child(label)
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        let opener = |label: std::borrow::Cow<'static, str>, primary: bool, id: &'static str| {
            let open = thread.clone();
            probed(
                format!("{id}-{n}"),
                button(id, label, primary).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_thread(&open, window, cx);
                })),
            )
        };
        let needs_you = thread.status == SessionStatus::NeedsYou;
        match thread.status {
            SessionStatus::Failed => buttons.push(opener(t!("activity.open_terminal"), false, "activity-terminal")),
            SessionStatus::Ready => buttons.push(opener(t!("activity.review"), false, "activity-review")),
            _ => {},
        }
        let card = div()
            .id(("activity-row", n))
            .w_full()
            .min_w_0()
            .group(SharedString::from(format!("activity-row-{n}")))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .when(unread, |this| this.bg(gpui::rgb(0x141416)).border_color(gpui::rgb(0x232326)))
            .when(selected, |this| this.bg(gpui::rgb(0x1a1a1d)).border_color(gpui::rgb(0x3a2c22)))
            .when(menu_open, |this| this.bg(brand::panel_raised()))
            .hover(|style| style.bg(brand::panel_raised()))
            .on_click(cx.listener(move |this, _, window, cx| {
                // The ⋯ inside the card just opened this card's menu.
                if this.activity.menu.as_deref() != Some(open.key.as_str()) {
                    this.open_thread(&open, window, cx);
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    this.activity.menu = Some(right.clone());
                    cx.notify();
                }),
            )
            .child(head)
            // What it asks is read in its terminal, one click away.
            .when(!needs_you, |this| {
                this.child(div().pl(px(21.0)).text_size(px(12.5)).line_clamp(2).text_color(theme.foreground).child(thread.detail.clone()))
            })
            .when(!needs_you, |this| this.child(
                div()
                    .pl(px(21.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(face)
                    .child(div().min_w_0().truncate().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(11.5)).text_color(theme.muted_foreground).child(place)),
            ))
            .when(!buttons.is_empty(), |this| this.child(div().pl(px(21.0)).mt(px(2.0)).flex().gap(px(6.0)).children(buttons)));
        crate::shell::templates::companies::probed_wide(format!("activity-row-{n}"), card)
    }

    /// A row's menu, as Orca's: Open, Go to Workspace, Copy Title, Copy Path, Mark Read (or
    /// Mark Unread) and Clear from List.
    fn activity_row_menu(&self, n: usize, thread: &Thread, open: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = crate::shell::pages::onboarding::probed(
            format!("activity-menu-{n}"),
            div()
                .id(("activity-menu-trigger", n))
                .size(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel()))
                .when(!open, |this| this.invisible().group_hover(format!("activity-row-{n}"), |style| style.visible()))
                .child(icon(ELLIPSIS).size(px(13.0)).text_color(theme.muted_foreground)),
        );
        let key = thread.key.clone();
        let (go, read_path, copy_title, copy_path, clear) =
            (thread.path.clone(), thread.path.clone(), thread.title.clone(), thread.path.clone(), thread.clone());
        let open_thread = thread.clone();
        let unread = thread.unread;
        let toggle = thread.clone();
        DropdownMenu::new(("activity-menu", n), open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(208.0))
            .trigger(trigger)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.activity.menu = open.then(|| key.clone());
                cx.notify();
            }))
            .label(t!("activity.agent"))
            .item(MenuItem::new(t!("common.open")).on_select(cx.listener(move |this, _, window, cx| this.open_thread(&open_thread, window, cx))))
            .item(MenuItem::new(t!("activity.go_to_workspace")).on_select(cx.listener(move |this, _, window, cx| {
                this.activity.menu = None;
                this.activity.showing = false;
                this.select_worktree(Some(go.clone()), window, cx);
            })))
            .separator()
            .item(MenuItem::new(t!("activity.copy_title")).on_select(cx.listener(move |this, _, _, cx| {
                this.activity.menu = None;
                cx.write_to_clipboard(ClipboardItem::new_string(copy_title.clone()));
                cx.notify();
            })))
            .item(MenuItem::new(t!("files.copy_path")).on_select(cx.listener(move |this, _, _, cx| {
                this.activity.menu = None;
                cx.write_to_clipboard(ClipboardItem::new_string(copy_path.to_string_lossy().to_string()));
                cx.notify();
            })))
            .separator()
            .item(MenuItem::new(if unread { t!("activity.mark_read") } else { t!("activity.mark_unread") }).on_select(cx.listener(move |this, _, _, cx| {
                this.activity.menu = None;
                if unread {
                    this.activity.log.mark_thread_read(&toggle.key, &read_path);
                } else {
                    this.activity.log.mark_thread_unread(&toggle.key);
                }
                this.activity.log.save();
                cx.notify();
            })))
            .separator()
            .item(MenuItem::new(t!("activity.clear_from_list")).on_select(cx.listener(move |this, _, _, cx| {
                this.activity.menu = None;
                this.activity.log.clear_thread(&clear.key, &clear.path, clear.at);
                this.activity.log.save();
                cx.notify();
            })))
            .into_any_element()
    }
}
