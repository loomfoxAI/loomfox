//! Code mode's MCP servers tab: every server the selected session's agent (Claude Code, else
//! Codex) can use, in one scrolling list, problems first; Find a server, All and Need you; Add
//! server (a URL, a command or a whole `claude mcp add` line); Sign in (`claude mcp login` in a
//! terminal of its own, the browser does the rest); why a server stopped at start; and Restart
//! and continue for a session that started before a server was added or signed in to (the same
//! conversation, resumed in place).
//!
//! The servers come from the agents' own settings and `claude mcp list`
//! ([`loomfox_agents::mcp`]), read off the UI thread when the tab opens, when the selection
//! moves, and after each change; changes go only through the agents' own commands. Settings ›
//! Connectors › Your agents ([`crate::shell::pages::mcp_agents`]) shares this state.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Div, Entity, FontWeight, Hsla, SharedString, Window, div, prelude::*, px, rgb};
use loomfox_agents::SessionStatus;
use loomfox_agents::mcp::{self, Agent, Scope, Seen, Server, Status, Stopped};

use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::terminal_view::{Launch, TerminalView};
use crate::shell::pages::onboarding::{probed, probed_shrink};
use crate::tokens::brand;
use crate::tokens::icons::{
    CHEVRON_LEFT, CIRCLE_CHECK, CIRCLE_HELP, CIRCLE_X, EXTERNAL_LINK, PENCIL, PLUS, ROTATE_CCW, SEARCH, X, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::scroll_area::ScrollArea;

/// How long a server added from Loomfox stays at the top while it isn't connected.
pub(in crate::shell) const FRESH_SECS: u64 = 30 * 60;
/// How long the restarted toast stays.
const TOAST_FOR: Duration = Duration::from_secs(8);
/// How long a stopped server is given to start when Loomfox looks for why it stopped.
const WHY_WAIT: Duration = Duration::from_secs(4);

/// What was read for one folder (or, for Settings, the home folder).
#[derive(Default)]
pub(in crate::shell) struct Loaded {
    pub servers: Vec<Server>,
    pub error: Option<String>,
    pub loading: bool,
    /// The folder Claude Code doesn't trust, whose own servers weren't checked
    /// ([`mcp::Loaded::unchecked`]).
    pub unchecked: Option<PathBuf>,
}

/// A sign-in running in a terminal of its own.
pub(in crate::shell) struct SignIn {
    pub name: String,
    pub cwd: PathBuf,
    output: Arc<Mutex<String>>,
    process: loomfox_term::PtyProcess,
    /// Kept so the terminal stays open until it ends.
    _pty: loomfox_term::HostPty,
}

impl SignIn {
    fn said(&self) -> String {
        self.output.lock().map(|text| text.clone()).unwrap_or_default()
    }

    pub fn url(&self) -> Option<String> {
        mcp::auth_url(&strip_escapes(&self.said()))
    }
}

/// Terminal escapes out of a program's output, for reading it.
fn strip_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() || c == '~' {
                            break;
                        }
                    }
                },
                Some(']') => {
                    for c in chars.by_ref() {
                        if c == '\u{7}' || c == '\\' {
                            break;
                        }
                    }
                },
                _ => {
                    chars.next();
                },
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// What the panel shows besides its list and Add server's form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum Pane {
    #[default]
    List,
    /// Use a connected account: the servers claude.ai gives Claude Code.
    Accounts,
    /// Import from another app.
    Import,
}

/// Add its servers to Codex, asked: the plugin's id and the servers it would add, or the names
/// Codex already has.
pub type CodexConfirm = (String, Result<Vec<Server>, Vec<String>>);

/// The panel's chips past All and Need you: where a server comes from.
fn source_of(server: &Server) -> usize {
    match server.scope {
        Scope::ClaudeAi => 3,
        Scope::Plugin(_) => 4,
        _ => 2,
    }
}

/// The MCP servers tab and Settings › Connectors › Your agents.
pub(in crate::shell) struct McpUi {
    pub search: Entity<TextInput>,
    /// The panel's chip: 0 all, 1 need you, 2 yours, 3 accounts, 4 plugins.
    pub filter: usize,
    /// The row clicked open for its details (a stopped one opens its why instead).
    pub details: Option<String>,
    /// Add server's menu, while open, and the pane it opened (Paste is [`McpUi::adding`]).
    pub add_menu: bool,
    pub pane: Pane,
    /// Import: what other apps have that this agent doesn't, and the ones ticked.
    pub imports: Vec<mcp::Found>,
    pub import_off: HashSet<usize>,
    /// The title's switch: Plugins rather than MCP servers, and its menu while open.
    pub plugins_view: bool,
    pub title_menu: bool,
    /// The marketplaces' plugins (None: being read), Find a plugin, the chip (0 all,
    /// 1 Claude Code, 2 Codex, 3 Gemini, 4 the company's marketplaces), Add marketplace's field
    /// while open, the plugin asked about before Install, and the selected company's
    /// marketplaces.
    pub plugins: Option<Vec<loomfox_agents::plugins::Plugin>>,
    pub plugin_search: Entity<TextInput>,
    pub plugin_filter: usize,
    pub adding_market: bool,
    pub market_input: Entity<TextInput>,
    pub plugin_confirm: Option<String>,
    /// Add its servers to Codex, asked first: the plugin's id and the servers it would add (or
    /// the names Codex already has, refused).
    pub codex_confirm: Option<CodexConfirm>,
    pub company_markets: Vec<String>,
    pub loaded: HashMap<PathBuf, Loaded>,
    pub seen: Seen,
    /// Add server, while open; Edit opens it too, with the server it changes.
    pub adding: bool,
    pub editing: Option<Server>,
    pub add_target: Entity<TextInput>,
    pub add_name: Entity<TextInput>,
    /// The name was typed by hand: the URL no longer fills it in.
    pub name_typed: bool,
    /// Use it in: only this project (local scope) rather than all.
    pub only_project: bool,
    /// Edit: the names of the server's environment variables and headers still to be kept
    /// (each can be cleared; values are never shown). Kept only for the same server, by
    /// [`mcp::may_keep`].
    pub kept_env: Vec<String>,
    pub kept_headers: Vec<String>,
    /// A change running, by server name, and what the last one said.
    pub changing: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    /// How the last Add went in each agent ([`mcp::run_plan`]).
    pub results: Vec<mcp::Added>,
    /// The agents Add writes into that are installed, read with the servers.
    pub installed: Vec<mcp::Target>,
    /// Turn off found several turned-on plugins of one name: (that name, their ids), to pick.
    pub which: Option<(String, Vec<String>)>,
    /// See why: for each server opened, what it would start and where (to ask first), or why
    /// Loomfox won't start it. This, `open`, `why` and `probing` are by [`mcp::server_key`]:
    /// an answer never carries over to a server whose folder, scope or command changed.
    pub why_gate: HashMap<String, Result<mcp::WhyRun, String>>,
    pub signin: Option<SignIn>,
    /// The row opened (the panel's stopped server; Settings' Manage).
    pub open: Option<String>,
    /// Why each stopped server stopped, as starting it said (None: it starts now).
    pub why: HashMap<String, Option<Stopped>>,
    pub probing: HashSet<String>,
    /// Restart notices put off with Later, by session file and server.
    pub later: HashSet<(PathBuf, String)>,
    /// Sessions to restart once their agent stops working, with the server that asked.
    pub when_idle: HashMap<PathBuf, String>,
    /// The session Restart and continue was pressed for while its agent was working: the busy
    /// question shows for it.
    pub asking: Option<PathBuf>,
    pub restarting: HashSet<PathBuf>,
    pub toast: Option<(String, Instant)>,
    /// Settings › Connectors: Your agents rather than Bots, its search and filter (0 all,
    /// 1 connected, 2 need you).
    pub agents_tab: bool,
    pub table_search: Entity<TextInput>,
    pub table_filter: usize,
}

impl McpUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            search: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("mcp.find").to_string())),
            filter: 0,
            details: None,
            add_menu: false,
            pane: Pane::List,
            imports: Vec::new(),
            import_off: HashSet::new(),
            plugins_view: false,
            title_menu: false,
            plugins: None,
            plugin_search: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("plugins.find").to_string())),
            plugin_filter: 0,
            adding_market: false,
            market_input: cx.new(|cx| TextInput::new(cx).placeholder(t!("plugins.market_placeholder").to_string())),
            plugin_confirm: None,
            codex_confirm: None,
            company_markets: Vec::new(),
            loaded: HashMap::new(),
            seen: Seen::load(),
            adding: false,
            editing: None,
            add_target: cx.new(|cx| TextInput::new(cx).placeholder("https://")),
            add_name: cx.new(TextInput::new),
            name_typed: false,
            only_project: false,
            kept_env: Vec::new(),
            kept_headers: Vec::new(),
            changing: None,
            error: None,
            notice: None,
            results: Vec::new(),
            installed: vec![mcp::Target::Claude],
            which: None,
            why_gate: HashMap::new(),
            signin: None,
            open: None,
            why: HashMap::new(),
            probing: HashSet::new(),
            later: HashSet::new(),
            when_idle: HashMap::new(),
            asking: None,
            restarting: HashSet::new(),
            toast: None,
            agents_tab: false,
            table_search: cx.new(|cx| TextInput::new(cx).bare().placeholder(t!("mcp.find").to_string())),
            table_filter: 0,
        }
    }
}

/// The selected session as the tab sees it.
#[derive(Clone)]
pub(in crate::shell) struct McpSession {
    pub view: Option<Entity<TerminalView>>,
    pub agent: Agent,
    pub cwd: PathBuf,
    pub file: Option<PathBuf>,
    pub working: bool,
    /// The project's name and the folder Only <project> adds for.
    pub project: Option<String>,
    /// When it (re)started.
    pub start: Option<u64>,
}

impl McpSession {
    /// Settings with nothing selected: Claude Code, all folders.
    pub fn home() -> Self {
        McpSession { view: None, agent: Agent::Claude, cwd: home(), file: None, working: false, project: None, start: None }
    }
}

/// The agent an agent id runs (a mode of Claude Code is Claude Code).
fn agent_of(id: &str) -> Option<Agent> {
    match loomfox_agents::catalog::variant_of(id).unwrap_or(id) {
        "claude" => Some(Agent::Claude),
        "codex" => Some(Agent::Codex),
        _ => None,
    }
}

/// The home folder Settings reads for.
pub(in crate::shell) fn home() -> PathBuf {
    loomfox_core::platform::home().map(PathBuf::from).unwrap_or_default()
}

/// Why See why won't start a server, as the row says it.
fn refused_words(refused: &mcp::WhyRefused) -> String {
    match refused {
        mcp::WhyRefused::NotYours => t!("mcp.why_not_yours").into(),
        mcp::WhyRefused::NotApproved => t!("mcp.why_refused").into(),
        mcp::WhyRefused::Untrusted(folder) => t!("mcp.why_untrusted", folder = folder.display().to_string()).into(),
        mcp::WhyRefused::Changed => t!("mcp.why_changed").into(),
    }
}

/// A row's line under its name: where it comes from.
pub(in crate::shell) fn source_line(server: &Server) -> String {
    match &server.scope {
        Scope::ClaudeAi => t!("mcp.from_claude_ai").into(),
        Scope::Plugin(_) => t!("mcp.from_plugin").into(),
        Scope::Project(_) => t!("mcp.from_project").into(),
        Scope::User | Scope::Local(_) => t!("mcp.from_you").into(),
        Scope::Listed => t!("mcp.from_listed").into(),
    }
}

/// A small pill button: outline, or the board's orange.
pub(in crate::shell) fn pill_button(id: impl Into<gpui::ElementId>, label: SharedString, orange: bool, glyph: Option<&'static [u8]>, theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(30.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(orange, |this| this.bg(brand::fox_orange()).text_color(rgb(0x1A1206)).hover(|this| this.opacity(0.9)))
        .when(!orange, |this| this.border_1().border_color(theme.border).text_color(theme.foreground).hover(|this| this.bg(brand::panel_raised())))
        .when_some(glyph, |this, glyph| this.child(icon(glyph).size(px(13.0)).text_color(if orange { rgb(0x1A1206).into() } else { theme.foreground })))
        .child(label)
}

/// A two-way choice, as the board's Use it in.
pub(in crate::shell) fn segmented(id: &'static str, options: [SharedString; 2], selected: usize, theme: &Theme, on: impl Fn(&usize, &mut Window, &mut gpui::App) + 'static) -> Div {
    let on = std::rc::Rc::new(on);
    div().flex().p(px(3.0)).rounded(px(9.0)).border_1().border_color(theme.border).bg(rgb(0x121214)).children(options.into_iter().enumerate().map(|(ix, label)| {
        let on = on.clone();
        probed(
            format!("{id}-{ix}"),
            div()
                .id((id, ix))
                .flex_1()
                .h(px(30.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(ix == selected, |this| this.bg(brand::panel_raised()).text_color(theme.foreground))
                .when(ix != selected, |this| this.text_color(theme.muted_foreground))
                .child(label)
                .on_click(move |_, window, cx| on(&ix, window, cx)),
        )
    }))
}

impl Shell {
    /// Subscriptions for the tab's inputs: Find narrows as you type, the URL fills the name in,
    /// Enter adds.
    pub(in crate::shell) fn mcp_subscriptions(&mut self, cx: &mut Context<Self>) -> Vec<gpui::Subscription> {
        vec![
            cx.subscribe(&self.mcp.search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&self.mcp.table_search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&self.mcp.plugin_search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&self.mcp.market_input, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Submit(_) = event {
                    this.plugins_add_market(cx);
                }
            }),
            cx.subscribe(&self.mcp.add_target, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change(text) => {
                    if !this.mcp.name_typed && this.mcp.editing.is_none() {
                        let name = mcp::parse_add(text).map(|spec| spec.name).unwrap_or_default();
                        this.mcp.add_name.update(cx, |input, cx| input.prefill(name, cx));
                    }
                    this.mcp.error = None;
                    cx.notify();
                },
                InputEvent::Submit(_) => this.mcp_add(cx),
            }),
            cx.subscribe(&self.mcp.add_name, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change(text) => {
                    // A change made by the URL filling it in isn't one you typed.
                    let filled = mcp::parse_add(&this.mcp.add_target.read(cx).text()).map(|spec| spec.name).unwrap_or_default();
                    if text.as_ref() != filled && input.read(cx).text().as_ref() == text.as_ref() {
                        this.mcp.name_typed = true;
                    }
                },
                InputEvent::Submit(_) => this.mcp_add(cx),
            }),
        ]
    }

    /// The selected session: the active tab's agent (Claude Code or Codex), its folder, and
    /// whether it is working. With no agent tab in front, Claude Code in the selected folder.
    pub(in crate::shell) fn mcp_session(&self, cx: &gpui::App) -> Option<McpSession> {
        let row = self.selected_row()?;
        let cwd = row.path.clone();
        let project = self.project_of(row).map(|project| project.name.clone());
        let view = self.active_tab().and_then(|tab| tab.terminal()).cloned();
        let agent = view.as_ref().and_then(|view| {
            let view = view.read(cx);
            match view.launch() {
                Launch::Agent(spec) => agent_of(&spec.id),
                Launch::Shell => view.front_agent().and_then(|spec| agent_of(&spec.id)),
            }
        });
        let Some(agent) = agent else {
            return Some(McpSession { view: None, agent: Agent::Claude, cwd, file: None, working: false, project, start: None });
        };
        let view = view?;
        let read = view.read(cx);
        let file = read.session_path().map(Path::to_path_buf);
        let started = file.as_deref().and_then(mcp::session_started).unwrap_or_else(|| read.opened());
        let start = Some(file.as_deref().map_or(started, |file| self.mcp.seen.session_start(file, started)));
        let working = read.status() == SessionStatus::Working;
        Some(McpSession { view: Some(view.clone()), agent, cwd, file, working, project, start })
    }

    /// Reads the servers for `cwd` (None: Settings, all folders) unless they are being read or
    /// were read already; `again` reads them anyway.
    pub(in crate::shell) fn mcp_load(&mut self, cwd: Option<PathBuf>, again: bool, cx: &mut Context<Self>) {
        self.mcp_load_in(cwd, again, false, cx);
    }

    /// [`Shell::mcp_load`]; `check_here` runs `claude mcp list` in a folder Claude Code doesn't
    /// trust, once, because you clicked the button that names it.
    pub(in crate::shell) fn mcp_load_in(&mut self, cwd: Option<PathBuf>, again: bool, check_here: bool, cx: &mut Context<Self>) {
        let key = cwd.clone().unwrap_or_else(home);
        let entry = self.mcp.loaded.entry(key.clone()).or_default();
        if entry.loading || (!again && (!entry.servers.is_empty() || entry.error.is_some())) {
            return;
        }
        entry.loading = true;
        cx.notify();
        let job = cx.background_spawn(async move { (mcp::load(&home(), cwd.as_deref(), check_here), mcp::installed_targets()) });
        cx.spawn(async move |this, cx| {
            let (mcp::Loaded { servers, error, unchecked }, installed) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.installed = installed;
                let names: Vec<String> = servers.iter().map(|server| server.name.clone()).collect();
                if this.mcp.seen.note(&names, loomfox_core::time::now_secs())
                    && let Err(error) = this.mcp.seen.save()
                {
                    eprintln!("loomfox: could not keep what MCP servers were seen: {error}");
                }
                // What was asked or seen holds only for servers still exactly the same; their
                // question is put again from the files as they are now.
                let keys: HashSet<String> = servers.iter().map(mcp::server_key).collect();
                this.mcp.why.retain(|key, _| keys.contains(key));
                this.mcp.why_gate.retain(|key, _| keys.contains(key));
                let asked: Vec<&Server> = servers.iter().filter(|server| this.mcp.why_gate.contains_key(&mcp::server_key(server))).collect();
                for server in asked {
                    let gate = mcp::why_gate(&home(), server).map_err(|refused| refused_words(&refused));
                    this.mcp.why_gate.insert(mcp::server_key(server), gate);
                }
                if this.mcp.open.as_ref().is_some_and(|open| !keys.contains(open)) && servers.iter().any(|server| server.status == Status::Failed) {
                    this.mcp.open = None;
                }
                this.mcp.loaded.insert(key, Loaded { servers, error, loading: false, unchecked });
                cx.notify();
            });
        })
        .detach();
    }

    /// Everything read again: after a change, every folder's list may differ.
    pub(in crate::shell) fn mcp_reload_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<PathBuf> = self.mcp.loaded.keys().cloned().collect();
        let home = home();
        for key in keys {
            let cwd = (key != home).then_some(key);
            self.mcp_load(cwd, true, cx);
        }
    }

    /// Opens the tab: reads the servers for the selected folder.
    pub(in crate::shell) fn mcp_opened(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.selected_row() {
            let cwd = row.path.clone();
            self.mcp_load(Some(cwd), false, cx);
        }
    }

    /// The servers for the session's folder, for its agent, in the list's order.
    pub(in crate::shell) fn mcp_servers_for(&self, session: &McpSession) -> Vec<Server> {
        self.mcp_servers(session).0
    }

    /// The names of the installed agents Add writes into, as the form and the menu say them.
    pub(in crate::shell) fn mcp_agents_line(&self) -> String {
        self.mcp.installed.iter().map(|target| target.name()).collect::<Vec<_>>().join(", ")
    }

    fn mcp_servers(&self, session: &McpSession) -> (Vec<Server>, bool, Option<String>) {
        let Some(loaded) = self.mcp.loaded.get(&session.cwd) else { return (Vec::new(), true, None) };
        let now = loomfox_core::time::now_secs();
        let mut servers: Vec<Server> = loaded.servers.iter().filter(|server| server.agents.contains(&session.agent)).cloned().collect();
        let seen = &self.mcp.seen;
        let start = session.start;
        mcp::sort(&mut servers, &|server: &Server| seen.just_added(server, now, FRESH_SECS) || start.is_some_and(|start| seen.after_start(server, start)));
        (servers, loaded.loading, loaded.error.clone())
    }

    /// Servers the session can use only after a restart, unless put off.
    fn mcp_restart_for(&self, session: &McpSession, servers: &[Server]) -> Vec<String> {
        let (Some(file), Some(start)) = (&session.file, session.start) else { return Vec::new() };
        servers
            .iter()
            .filter(|server| self.mcp.seen.after_start(server, start))
            .filter(|server| !self.mcp.later.contains(&(file.clone(), server.name.clone())))
            .map(Server::display)
            .collect()
    }

    pub(in crate::shell) fn mcp_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = self.mcp_session(cx) else {
            return div().p_4().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("mcp.no_agent").to_string()).into_any_element();
        };
        let body = match (self.mcp.adding, self.mcp.pane) {
            (true, _) => self.mcp_add_form(&session, theme, cx),
            (false, Pane::List) if self.mcp.plugins_view => self.plugins_pane(theme, cx),
            (false, Pane::Accounts) => self.mcp_accounts_pane(&session, theme, cx),
            (false, Pane::Import) => self.mcp_import_pane(&session, theme, cx),
            (false, Pane::List) => self.mcp_list(&session, theme, cx),
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(body)
            .children(self.mcp_add_menu(&session, theme, cx))
            .children(self.mcp_title_menu(&session, theme, cx))
            .children(self.mcp_toast(theme))
            .into_any_element()
    }

    fn mcp_list(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (servers, loading, error) = self.mcp_servers(session);
        let restart = self.mcp_restart_for(session, &servers);
        let query = self.mcp.search.read(cx).text().to_string();
        let now = loomfox_core::time::now_secs();
        let start = session.start;
        let fresh = |server: &Server| self.mcp.seen.just_added(server, now, FRESH_SECS);
        let after = |server: &Server| start.is_some_and(|start| self.mcp.seen.after_start(server, start));
        let need = servers.iter().filter(|server| server.status.needs_you() || after(server)).count();
        let shown: Vec<&Server> = servers
            .iter()
            .filter(|server| mcp::matches(server, &query))
            .filter(|server| match self.mcp.filter {
                0 => true,
                1 => server.status.needs_you() || after(server) || fresh(server),
                source => source_of(server) == source,
            })
            .collect();
        let agent_icon = crate::shell::atoms::logos::agent_glyph(session.agent.id(), session.agent.name(), 13.0);
        let subline = if session.view.is_some() { t!("mcp.subline", agent = session.agent.name()) } else { t!("mcp.subline_here", agent = session.agent.name()) };
        let head = div()
            .flex_none()
            .px_4()
            .pt(px(14.0))
            .pb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().flex().child(self.mcp_title_switch(t!("mcp.title").into(), theme, cx)))
                    .child(probed(
                        "mcp-add",
                        pill_button("mcp-add", t!("mcp.add_server").into(), false, Some(PLUS), theme).on_click(cx.listener(|this, _, _, cx| this.mcp_toggle_add_menu(cx))),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.5))
                    .text_color(theme.muted_foreground)
                    .child(agent_icon)
                    .child(subline.to_string()),
            );
        let notice = self.mcp_restart_notice(session, &restart, theme, cx);
        let search_text = query.clone();
        let search = div()
            .flex_none()
            .mx_4()
            .h(px(36.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(if search_text.is_empty() { theme.border } else { brand::fox_orange() })
            .bg(rgb(0x121214))
            .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
            .child(div().flex_1().min_w_0().child(probed("mcp-search", self.mcp.search.clone())))
            .when(!search_text.is_empty(), |this| {
                this.child(probed(
                    "mcp-search-clear",
                    div()
                        .id("mcp-search-clear")
                        .cursor_pointer()
                        .child(icon(X).size(px(13.0)).text_color(theme.muted_foreground))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mcp.search.update(cx, |input, cx| input.prefill("", cx));
                            cx.notify();
                        })),
                ))
            });
        let filter = |id: &'static str, label: String, glyph: Option<(&'static [u8], Hsla)>, which: usize, cx: &mut Context<Self>| {
            let on = self.mcp.filter == which;
            probed(
                id,
                div()
                    .id(id)
                    .h(px(28.0))
                    .px(px(11.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_features(crate::tokens::fonts::numeric())
                    .cursor_pointer()
                    .when(on, |this| this.bg(brand::panel_raised()).text_color(theme.foreground))
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .when_some(glyph, |this, (glyph, color)| this.child(icon(glyph).size(px(13.0)).text_color(color)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.filter = which;
                        cx.notify();
                    })),
            )
        };
        let filters = div()
            .flex_none()
            .px_4()
            .pt(px(10.0))
            .pb(px(10.0))
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .child(filter("mcp-filter-all", t!("mcp.all", count = servers.len()).into(), None, 0, cx))
            .child(filter("mcp-filter-need", t!("mcp.need_you", count = need).into(), Some((CIRCLE_HELP, brand::fox_orange())), 1, cx));
        let count = |which: usize| servers.iter().filter(|server| source_of(server) == which).count();
        let mut filters = filters;
        for (which, id, key) in [(2, "mcp-filter-yours", "mcp.yours"), (3, "mcp-filter-accounts", "mcp.accounts"), (4, "mcp-filter-plugins", "mcp.plugins")] {
            let count = count(which);
            // A chip for nothing would only empty the list.
            if count > 0 || self.mcp.filter == which {
                filters = filters.child(filter(id, t!(key, count = count).into(), None, which, cx));
            }
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(folder) = self.mcp.loaded.get(&session.cwd).and_then(|loaded| loaded.unchecked.clone()) {
            rows.push(self.mcp_unchecked_card(&folder, theme, cx));
        }
        let quiet = |text: String| div().px_4().py_3().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text).into_any_element();
        // What the last change did goes first, where it was asked for.
        if let Some(error) = &self.mcp.error {
            rows.push(div().px_4().py_2().text_size(px(12.0)).text_color(brand::apricot()).child(error.clone()).into_any_element());
        }
        if let Some(which) = self.mcp_which(theme, cx) {
            rows.push(which);
        }
        if let Some(notice) = &self.mcp.notice {
            rows.push(quiet(notice.clone()));
        }
        rows.extend(self.mcp_results(theme));
        rows.extend(shown.iter().enumerate().map(|(ix, server)| self.mcp_server_row(ix, server, session, fresh(server), after(server), theme, cx)));
        if !query.trim().is_empty() {
            rows.push(quiet(if shown.is_empty() { t!("mcp.none_found").into() } else { t!("mcp.shown_of", shown = shown.len(), total = servers.len()).into() }));
        } else if servers.is_empty() && loading {
            rows.push(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(crate::shell::glyph_mark(Glyph::Working, 12.0, "mcp-loading", theme, cx))
                    .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("mcp.loading").to_string()))
                    .into_any_element(),
            );
        } else if servers.is_empty() && error.is_none() {
            rows.push(quiet(t!("mcp.none").into()));
        }
        if let Some(error) = error {
            rows.push(div().px_4().py_2().text_size(px(12.0)).text_color(brand::apricot()).child(t!("mcp.list_error", error = error).to_string()).into_any_element());
        }
        if query.trim().is_empty() && (!loading || !servers.is_empty()) {
            let cwd = session.cwd.clone();
            rows.push(
                div()
                    .px_4()
                    .py_3()
                    .child(probed(
                        "mcp-refresh",
                        div()
                            .id("mcp-refresh")
                            .text_size(px(12.0))
                            .text_color(if loading { theme.muted_foreground } else { brand::apricot() })
                            .when(!loading, |this| {
                                this.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.mcp_load(Some(cwd.clone()), true, cx)))
                            })
                            .child(if loading { t!("mcp.loading").to_string() } else { t!("mcp.refresh").to_string() }),
                    ))
                    .into_any_element(),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .children(notice)
            .child(search)
            .child(filters)
            .child(div().flex_none().h(px(1.0)).bg(theme.border))
            .child(ScrollArea::new("mcp-scroll").flex_1().min_h_0().child(div().flex().flex_col().children(rows)))
            .into_any_element()
    }

    /// A folder Claude Code doesn't trust: its own servers weren't started to check them, and
    /// a button that names it checks them there once.
    fn mcp_unchecked_card(&self, folder: &Path, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| folder.display().to_string());
        let cwd = folder.to_path_buf();
        div()
            .mx_4()
            .my(px(10.0))
            .p(px(14.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(rgb(0x121214))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(t!("mcp.unchecked_title", folder = name).to_string()))
            .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(t!("mcp.unchecked_body").to_string()))
            .child(div().pt(px(4.0)).flex().child(probed(
                "mcp-check-here",
                pill_button("mcp-check-here", t!("mcp.unchecked_go", folder = name).into(), false, None, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.mcp_load_in(Some(cwd.clone()), true, true, cx))),
            )))
            .into_any_element()
    }

    /// How the last Add went, a line per agent: added, added without the secrets it can't take
    /// safely (named, to set there), or why not.
    pub(in crate::shell) fn mcp_results(&self, theme: &Theme) -> Vec<AnyElement> {
        self.mcp
            .results
            .iter()
            .enumerate()
            .map(|(ix, added)| {
                let agent = added.target.name();
                let (glyph, color, text) = match &added.result {
                    Ok(missing) if missing.is_empty() => (CIRCLE_CHECK, brand::success(), t!("mcp.result_added", agent = agent).to_string()),
                    Ok(missing) => (CIRCLE_HELP, brand::fox_orange(), t!("mcp.result_missing", agent = agent, keys = missing.join(", ")).to_string()),
                    Err(error) if *error == mcp::local_only(added.target) => (CIRCLE_HELP, theme.muted_foreground, t!("mcp.result_local", agent = agent).to_string()),
                    Err(error) => (CIRCLE_X, theme.destructive, t!("mcp.result_failed", agent = agent, error = error).to_string()),
                };
                probed(
                    format!("mcp-result-{ix}"),
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_4()
                        .py(px(6.0))
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .child(div().pt(px(2.0)).child(icon(glyph).size(px(14.0)).text_color(color)))
                        .child(div().flex_1().min_w_0().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.foreground).child(text)),
                )
                .into_any_element()
            })
            .collect()
    }

    /// Turn off found more than one turned-on plugin of that name: each by its full id, to pick.
    fn mcp_which(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (name, ids) = self.mcp.which.clone()?;
        Some(
            div()
                .px_4()
                .py(px(10.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.foreground).child(t!("mcp.which_one", name = name).to_string()))
                .child(div().flex().flex_wrap().gap(px(8.0)).children(ids.into_iter().enumerate().map(|(ix, id)| {
                    let pick = id.clone();
                    probed(
                        format!("mcp-which-{ix}"),
                        pill_button(("mcp-which", ix), id.into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                            this.mcp.which = None;
                            this.mcp_turn_off_plugin(pick.clone(), cx);
                        })),
                    )
                })))
                .into_any_element(),
        )
    }

    /// One server's row: its mark, name, line and action; a sign-in or a stopped server opens
    /// beneath it.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn mcp_server_row(&self, ix: usize, server: &Server, session: &McpSession, fresh: bool, after: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = server.display();
        let signing = self.mcp.signin.as_ref().filter(|signin| signin.name == server.name);
        let open = self.mcp.open.as_deref() == Some(mcp::server_key(server).as_str()) && server.status == Status::Failed;
        let orange = brand::fox_orange();
        let red = theme.destructive;
        let (line, color) = if signing.is_some() {
            (t!("mcp.waiting_browser").to_string(), theme.muted_foreground)
        } else if after {
            (t!("mcp.ready_after_restart").to_string(), orange)
        } else if fresh && server.status == Status::NeedsAuth {
            (format!("{} · {}", t!("mcp.added_now"), t!("mcp.needs_signin")), orange)
        } else {
            match server.status {
                Status::NeedsAuth => (t!("mcp.needs_signin").to_string(), orange),
                Status::Failed => (t!("mcp.stopped").to_string(), red),
                Status::Pending => (t!("mcp.pending").to_string(), theme.muted_foreground),
                Status::NotChecked => (format!("{} · {}", source_line(server), t!("mcp.not_checked")), theme.muted_foreground),
                Status::Connected | Status::Unknown => (source_line(server), theme.muted_foreground),
            }
        };
        let key = server.name.clone();
        let action: AnyElement = if signing.is_some() {
            crate::shell::glyph_mark(Glyph::Working, 14.0, format!("mcp-signing-{ix}"), theme, cx).into_any_element()
        } else if after {
            icon(CIRCLE_HELP).size(px(15.0)).text_color(orange).into_any_element()
        } else if open {
            icon(CIRCLE_X).size(px(15.0)).text_color(red).into_any_element()
        } else {
            match server.status {
                Status::NeedsAuth => {
                    let cwd = session.cwd.clone();
                    probed(
                        format!("mcp-signin-{ix}"),
                        pill_button(("mcp-signin", ix), t!("mcp.sign_in").into(), fresh, None, theme)
                            .on_click(cx.listener(move |this, _, _, cx| this.mcp_sign_in(key.clone(), cwd.clone(), cx))),
                    )
                },
                Status::Failed => {
                    let server = server.clone();
                    probed(
                        format!("mcp-why-{ix}"),
                        pill_button(("mcp-why", ix), t!("mcp.see_why").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                            // The row's own click would close it again.
                            cx.stop_propagation();
                            this.mcp.open = Some(mcp::server_key(&server));
                            this.mcp_why_open(&server, cx);
                        })),
                    )
                },
                Status::Connected => icon(CIRCLE_CHECK).size(px(15.0)).text_color(theme.muted_foreground).into_any_element(),
                _ => div().into_any_element(),
            }
        };
        // A row without a button of its own shows ⋯ on hover (and Turn off for a plugin's).
        let quiet = signing.is_none() && !after && !open && !matches!(server.status, Status::NeedsAuth | Status::Failed);
        let group = SharedString::from(format!("mcp-row-{ix}"));
        let shown = self.mcp.details.as_deref() == Some(server.name.as_str()) && quiet;
        let action: AnyElement = if quiet {
            let more = server.name.clone();
            let mut hover = div()
                .absolute()
                .right_0()
                .top(px(-4.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .bg(rgb(0x141416))
                .when(!shown, |this| this.invisible().group_hover(group.clone(), |this| this.visible()));
            if let Scope::Plugin(plugin) = &server.scope {
                let plugin = plugin.clone();
                hover = hover.child(probed(
                    format!("mcp-turn-off-{ix}"),
                    pill_button(("mcp-turn-off", ix), t!("mcp.turn_off").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.mcp_turn_off_plugin(plugin.clone(), cx);
                    })),
                ));
            }
            hover = hover.child(probed(
                format!("mcp-more-{ix}"),
                pill_button(("mcp-more", ix), "⋯".into(), shown, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.mcp_toggle_details(&more, cx);
                })),
            ));
            div().relative().flex_none().h(px(15.0)).child(action).child(hover).into_any_element()
        } else {
            action
        };
        let logo = crate::shell::atoms::logos::server_logo(server, 26.0);
        let opens = server.clone();
        let top = div()
            .id(("mcp-row-top", ix))
            .w_full()
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                // A stopped server opens why it stopped; the rest their details.
                if opens.status == Status::Failed {
                    if this.mcp.open.as_deref() == Some(mcp::server_key(&opens).as_str()) {
                        this.mcp.open = None;
                    } else {
                        this.mcp.open = Some(mcp::server_key(&opens));
                        this.mcp_why_open(&opens, cx);
                    }
                    cx.notify();
                } else {
                    this.mcp_toggle_details(&opens.name, cx);
                }
            }))
            .child(logo)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(name.clone()))
                    .child(div().truncate().text_size(px(12.0)).text_color(color).child(line)),
            )
            .child(action);
        let mut row = div()
            .group(group)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px_4()
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .hover(|this| this.bg(rgb(0x141416)))
            .when(shown, |this| this.bg(rgb(0x141416)))
            .child(probed(format!("mcp-row-{ix}"), top));
        if let Some(signin) = signing {
            let url = signin.url();
            row = row.child(
                div()
                    .pl(px(36.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_size(px(13.0)).line_height(px(19.0)).text_color(theme.foreground).child(t!("mcp.signin_help", name = name).to_string()))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .when_some(url, |this, url| {
                                this.child(probed(
                                    "mcp-open-again",
                                    pill_button("mcp-open-again", t!("mcp.open_again").into(), false, Some(EXTERNAL_LINK), theme).on_click(move |_, _, cx| cx.open_url(&url)),
                                ))
                            })
                            .child(probed(
                                "mcp-signin-cancel",
                                pill_button("mcp-signin-cancel", t!("mcp.cancel").into(), false, None, theme).on_click(cx.listener(|this, _, _, cx| this.mcp_cancel_sign_in(cx))),
                            )),
                    ),
            );
        } else if open {
            row = row.child(self.mcp_why_box(server, session, theme, cx));
        } else if shown {
            row = row.child(self.mcp_details(server, session, theme, cx));
        }
        row.into_any_element()
    }

    fn mcp_toggle_details(&mut self, name: &str, cx: &mut Context<Self>) {
        self.mcp.details = if self.mcp.details.as_deref() == Some(name) { None } else { Some(name.to_string()) };
        cx.notify();
    }

    /// A row's details, opened by clicking it: its address, where it is used, and what can be
    /// done with it (Edit, the other agent, Sign out, Remove), or who keeps it.
    fn mcp_details(&self, server: &Server, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let muted = |text: String| div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text);
        let target = server.transport.target();
        let place = match &server.scope {
            Scope::User => t!("mcp.all_projects").to_string(),
            Scope::Local(folder) | Scope::Project(folder) => {
                t!("mcp.only", project = folder.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()).to_string()
            },
            Scope::Plugin(_) => t!("mcp.in_plugin", plugin = server.scope.plugin_name().unwrap_or_default()).to_string(),
            Scope::ClaudeAi => t!("mcp.from_claude_ai").to_string(),
            Scope::Listed => t!("mcp.from_listed").to_string(),
        };
        let mut controls: Vec<AnyElement> = Vec::new();
        let mut note: Option<(String, String)> = None;
        match &server.scope {
            Scope::Plugin(_) => note = Some((t!("mcp.kept_by_plugin").into(), t!("mcp.turn_off_help").into())),
            Scope::ClaudeAi => note = Some((t!("mcp.kept_by_claude_ai").into(), t!("mcp.kept_by_claude_ai_help").into())),
            Scope::Listed => note = Some((t!("mcp.kept_listed").into(), t!("mcp.kept_listed_help").into())),
            _ => {
                let edit = server.clone();
                controls.push(probed(
                    "mcp-details-edit",
                    pill_button("mcp-details-edit", t!("mcp.edit").into(), false, Some(PENCIL), theme)
                        .on_click(cx.listener(move |this, _, window, cx| this.mcp_open_add(Some(edit.clone()), window, cx))),
                ));
                let other = match session.agent {
                    Agent::Claude if !server.in_codex() && mcp::find("codex").is_some() => Some((Agent::Codex, t!("mcp.add_to_codex"))),
                    Agent::Codex if !server.in_claude() && mcp::find("claude").is_some() => Some((Agent::Claude, t!("mcp.add_to_claude"))),
                    _ => None,
                };
                if let Some((to, label)) = other {
                    let copy = server.clone();
                    controls.push(probed(
                        "mcp-details-copy",
                        pill_button("mcp-details-copy", label.into(), false, None, theme)
                            .child(crate::shell::atoms::logos::agent_glyph(to.id(), to.name(), 13.0))
                            .on_click(cx.listener(move |this, _, _, cx| this.mcp_copy_to(copy.clone(), to, cx))),
                    ));
                }
                if server.in_claude() && server.transport.is_remote() && server.status == Status::Connected {
                    let out = server.clone();
                    controls.push(probed(
                        "mcp-details-sign-out",
                        pill_button("mcp-details-sign-out", t!("mcp.sign_out").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.mcp_sign_out(out.clone(), cx))),
                    ));
                }
                let remove = server.clone();
                controls.push(probed(
                    "mcp-details-remove",
                    pill_button("mcp-details-remove", t!("mcp.remove").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.mcp_remove(remove.clone(), cx))),
                ));
            },
        }
        div()
            .pl(px(36.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(!target.is_empty(), |this| this.child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.foreground).child(target)))
            .child(muted(place))
            .when_some(note, |this, (title, help)| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(title))
                        .child(muted(help)),
                )
            })
            .when(!controls.is_empty(), |this| this.child(div().flex().flex_wrap().gap(px(8.0)).children(controls)))
    }

    /// Turn off on a plugin's server: `claude plugin disable`, which turns off the whole plugin
    /// (its servers, skills and commands) until it is turned on again.
    /// `plugin` is its full `name@marketplace` when Loomfox read it from the install; a bare name
    /// (only `claude mcp list` named it) is turned off only when exactly one turned-on plugin
    /// has it, else Which one? asks.
    fn mcp_turn_off_plugin(&mut self, plugin: String, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let bare = plugin.split('@').next().unwrap_or(&plugin).to_string();
        let id = match mcp::installed_plugin(&home(), &plugin) {
            Ok(id) => id,
            Err(ids) if ids.len() > 1 => {
                self.mcp.which = Some((bare, ids));
                cx.notify();
                return;
            },
            Err(_) => {
                self.mcp.error = Some(t!("mcp.no_such_plugin", name = bare).into());
                cx.notify();
                return;
            },
        };
        let done = t!("mcp.done_turned_off", name = bare).to_string();
        self.mcp.which = None;
        self.mcp.changing = Some(id.clone());
        cx.notify();
        let job = cx.background_spawn(async move {
            let args = mcp::plugin_switch_args(&id, false).ok_or_else(|| t!("mcp.no_such_plugin", name = id).to_string())?;
            let out = mcp::run(Agent::Claude, &args, &home(), mcp::CHANGE_TIMEOUT)?;
            if out.ok() { Ok(()) } else { Err(out.said()) }
        });
        self.mcp_after(job, done, cx);
    }

    /// Why a server stopped at start: the explanation, the error it gave and its exit code,
    /// then Try again, Edit and Remove.
    fn mcp_why_box(&self, server: &Server, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let key = mcp::server_key(server);
        let probing = self.mcp.probing.contains(&key);
        let why = self.mcp.why.get(&key);
        let mut text = t!("mcp.stopped_why", agent = session.agent.name()).to_string();
        if let Some(var) = why.and_then(|why| why.as_ref()).and_then(|why| mcp::missing_variable(&why.error)) {
            text = format!("{text} {}", t!("mcp.stopped_var", var = var));
        }
        let error_box = match why {
            _ if probing => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(crate::shell::glyph_mark(Glyph::Working, 12.0, "mcp-probing", theme, cx))
                    .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("mcp.checking_why").to_string())),
            ),
            Some(Some(stopped)) => {
                let time = loomfox_core::time::local(stopped.at).hm;
                let foot = match stopped.code {
                    Some(code) => t!("mcp.exit_at", code = code, time = time),
                    None => t!("mcp.at", time = time),
                };
                Some(
                    div()
                        .p(px(12.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(rgb(0x121214))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.destructive).child(stopped.error.clone()))
                        .child(div().font_features(crate::tokens::fonts::numeric()).text_size(px(12.0)).text_color(theme.muted_foreground).child(foot.to_string())),
                )
            },
            Some(None) => Some(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("mcp.started_fine").to_string())),
            // Not run yet: what it would start, to ask first; or why it won't be started.
            None => match self.mcp.why_gate.get(&key) {
                Some(Ok(run)) => Some(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(t!("mcp.why_ask").to_string()))
                        .child(
                            probed_shrink(
                                "mcp-why-command",
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .p(px(10.0))
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(rgb(0x121214))
                                    .text_size(px(12.5))
                                    .line_height(px(18.0))
                                    .text_color(theme.foreground)
                                    .child(run.command.clone()),
                            ),
                        )
                        .child(probed("mcp-why-folder", div().text_size(px(12.0)).text_color(theme.muted_foreground).child(t!("mcp.why_folder", folder = run.folder.display().to_string()).to_string())))
                        .when(!server.transport.env.is_empty(), |this| {
                            this.child(div().text_size(px(12.0)).text_color(theme.muted_foreground).child(t!("mcp.why_env", keys = server.transport.env.keys().cloned().collect::<Vec<_>>().join(", ")).to_string()))
                        }),
                ),
                Some(Err(refused)) => Some(div().child(probed("mcp-why-refused", div().flex_1().min_w_0().text_size(px(12.5)).line_height(px(18.0)).text_color(brand::apricot()).child(refused.clone())))),
                None => None,
            },
        };
        let ran = why.is_some();
        // Only what you were shown, and only while it still is ([`mcp::why_checked`]).
        let asked = match self.mcp.why_gate.get(&key) {
            Some(Ok(run)) => Some(run.clone()),
            _ => None,
        };
        let may_run = asked.is_some();
        let (again, edit, remove) = (server.clone(), server.clone(), server.clone());
        let cwd = session.cwd.clone();
        div()
            .pl(px(36.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().text_size(px(13.0)).line_height(px(19.0)).text_color(theme.foreground).child(text))
            .children(error_box)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .when(may_run, |this| {
                        let (id, label) = if ran { ("mcp-try-again", t!("mcp.try_again")) } else { ("mcp-why-run", t!("mcp.why_run")) };
                        this.child(probed(
                            id,
                            pill_button(id, label.into(), !ran, Some(ROTATE_CCW), theme).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(asked) = &asked {
                                    this.mcp_why(&again, asked, cx);
                                }
                                let cwd = cwd.clone();
                                this.mcp_load(Some(cwd), true, cx);
                            })),
                        ))
                    })
                    .when(server.scope.editable(), |this| {
                        this.child(probed(
                            "mcp-edit",
                            pill_button("mcp-edit", t!("mcp.edit").into(), false, Some(PENCIL), theme)
                                .on_click(cx.listener(move |this, _, window, cx| this.mcp_open_add(Some(edit.clone()), window, cx))),
                        ))
                        .child(probed(
                            "mcp-remove",
                            pill_button("mcp-remove", t!("mcp.remove").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.mcp_remove(remove.clone(), cx))),
                        ))
                    }),
            )
    }

    /// Restart to use X, or (while the agent works) Claude Code is still working.
    fn mcp_restart_notice(&self, session: &McpSession, restart: &[String], theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = session.file.clone()?;
        let view = session.view.clone()?;
        let name = restart.first()?.clone();
        let restarting = self.mcp.restarting.contains(&file);
        let queued = self.mcp.when_idle.contains_key(&file);
        let busy = session.working && self.mcp.asking.as_ref() == Some(&file);
        let card = div()
            .flex_none()
            .mx_4()
            .mb(px(10.0))
            .p(px(14.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(brand::fox_orange().opacity(0.35))
            .bg(brand::fox_orange().opacity(0.07))
            .flex()
            .flex_col()
            .gap(px(6.0));
        let title = |text: String| div().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(brand::apricot()).child(text);
        let body = |text: String| div().text_size(px(12.5)).line_height(px(19.0)).text_color(theme.foreground).child(text);
        let element = if busy && !queued {
            let (now_view, now_name) = (view.clone(), name.clone());
            let (wait_file, wait_name) = (file.clone(), name.clone());
            card.child(title(t!("mcp.busy_title", agent = session.agent.name()).into()))
                .child(body(t!("mcp.busy_body").into()))
                .child(
                    div()
                        .pt(px(6.0))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(8.0))
                        .child(probed(
                            "mcp-restart-when-done",
                            pill_button("mcp-restart-when-done", t!("mcp.restart_when_done").into(), true, Some(ROTATE_CCW), theme).on_click(cx.listener(move |this, _, _, cx| {
                                this.mcp_restart_when_idle(wait_file.clone(), view.clone(), wait_name.clone(), cx);
                            })),
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(probed(
                                    "mcp-restart-now",
                                    pill_button("mcp-restart-now", t!("mcp.restart_now").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                                        this.mcp.asking = None;
                                        this.mcp_restart(now_view.clone(), now_name.clone(), cx);
                                    })),
                                ))
                                .child(probed(
                                    "mcp-restart-cancel",
                                    pill_button("mcp-restart-cancel", t!("mcp.cancel").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                                        // Cancel only closes the question; the notice stays.
                                        this.mcp.asking = None;
                                        cx.notify();
                                    })),
                                )),
                        ),
                )
        } else {
            let (go_view, go_name, go_file, working) = (view.clone(), name.clone(), file.clone(), session.working);
            let later = (file.clone(), restart.to_vec());
            let label: SharedString = if restarting {
                t!("mcp.restarting").into()
            } else if queued {
                t!("mcp.restart_queued").into()
            } else {
                t!("mcp.restart_continue").into()
            };
            card.child(title(t!("mcp.restart_title", name = name).into())).child(body(t!("mcp.restart_body").into())).child(
                div()
                    .pt(px(6.0))
                    .flex()
                    .gap(px(8.0))
                    .child(probed(
                        "mcp-restart",
                        pill_button("mcp-restart", label, true, Some(ROTATE_CCW), theme).when(!restarting && !queued, |this| {
                            this.on_click(cx.listener(move |this, _, _, cx| {
                                if working {
                                    this.mcp.asking = Some(go_file.clone());
                                    cx.notify();
                                } else {
                                    this.mcp_restart(go_view.clone(), go_name.clone(), cx);
                                }
                            }))
                        }),
                    ))
                    .when(!restarting, |this| {
                        this.child(probed(
                            "mcp-later",
                            pill_button("mcp-later", t!("mcp.later").into(), false, None, theme)
                                .on_click(cx.listener(move |this, _, _, cx| this.mcp_later(&later.0, &later.1, cx))),
                        ))
                    }),
            )
        };
        Some(element.into_any_element())
    }

    /// Later (or Cancel): the notice for these servers, by their shown names, put off for this
    /// session; a restart waiting for it to finish is dropped too.
    fn mcp_later(&mut self, file: &Path, names: &[String], cx: &mut Context<Self>) {
        let servers: Vec<String> = self
            .mcp
            .loaded
            .values()
            .flat_map(|loaded| loaded.servers.iter())
            .filter(|server| names.contains(&server.display()))
            .map(|server| server.name.clone())
            .collect();
        for server in servers {
            self.mcp.later.insert((file.to_path_buf(), server));
        }
        self.mcp.when_idle.remove(file);
        cx.notify();
    }

    fn mcp_toast(&self, theme: &Theme) -> Option<AnyElement> {
        let (name, at) = self.mcp.toast.as_ref()?;
        if at.elapsed() > TOAST_FOR {
            return None;
        }
        Some(
            probed(
                "mcp-toast",
                div()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(brand::panel_raised())
                    .shadow_lg()
                    .flex()
                    .gap(px(10.0))
                    .child(icon(CIRCLE_CHECK).size(px(16.0)).text_color(brand::success()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(t!("mcp.toast_title").to_string()))
                            .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.foreground).child(t!("mcp.toast_body", name = name).to_string())),
                    ),
            )
            .into_any_element(),
        )
        .map(|toast| div().absolute().bottom(px(14.0)).left(px(14.0)).right(px(14.0)).child(toast).into_any_element())
    }

    // Add server.

    fn mcp_add_form(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.mcp.editing.is_some();
        let title = if editing { t!("mcp.edit_server") } else { t!("mcp.add_server") };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .pt(px(14.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(probed(
                        "mcp-add-back",
                        div()
                            .id("mcp-add-back")
                            .cursor_pointer()
                            .child(icon(CHEVRON_LEFT).size(px(16.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(|this, _, _, cx| this.mcp_close_add(cx))),
                    ))
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::BOLD).text_color(brand::done()).child(title.to_string())),
            )
            .child(ScrollArea::new("mcp-add-scroll").flex_1().min_h_0().child(self.mcp_add_fields(session, theme, cx).px_4().pb_4()))
            .into_any_element()
    }

    /// Add server's fields and buttons: the panel's form and Settings' card.
    pub(in crate::shell) fn mcp_add_fields(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let label = |text: String| div().text_size(px(12.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(text);
        let help = |text: String| div().text_size(px(12.0)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text);
        let busy = self.mcp.changing.is_some();
        let editing = self.mcp.editing.is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(label(t!("mcp.url_or_command").into()))
            .child(probed("mcp-add-target", self.mcp.add_target.clone()))
            .child(help(t!("mcp.url_help").into()))
            .child(div().h(px(10.0)))
            .child(label(t!("mcp.name").into()))
            .child(probed("mcp-add-name", self.mcp.add_name.clone()))
            .child(help(t!("mcp.name_help").into()))
            .child(div().h(px(10.0)))
            .children(self.mcp_kept(theme, cx))
            .when_some(session.project.clone(), |this, project| {
                this.child(label(t!("mcp.use_in").into()))
                    .child(segmented(
                        "mcp-use-in",
                        [t!("mcp.all_projects").into(), t!("mcp.only", project = project).into()],
                        usize::from(self.mcp.only_project),
                        theme,
                        cx.listener(|this: &mut Shell, ix: &usize, _, cx| {
                            this.mcp.only_project = *ix == 1;
                            cx.notify();
                        }),
                    ))
                    .child(div().h(px(10.0)))
            })
            .child(help(if editing { t!("mcp.saved_help_edit").into() } else { t!("mcp.saved_help", agents = self.mcp_agents_line()).into() }))
            .children(self.mcp.error.clone().map(|error| div().pt_1().text_size(px(12.0)).text_color(brand::apricot()).child(error)))
            .children(self.mcp_results(theme))
            .child(
                div()
                    .pt(px(12.0))
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(probed(
                        "mcp-add-cancel",
                        pill_button("mcp-add-cancel", t!("mcp.cancel").into(), false, None, theme).h(px(36.0)).px(px(16.0)).on_click(cx.listener(|this, _, _, cx| this.mcp_close_add(cx))),
                    ))
                    .child(probed(
                        "mcp-add-save",
                        pill_button("mcp-add-save", if busy { t!("mcp.adding").into() } else if editing { t!("mcp.save").into() } else { t!("mcp.add").into() }, true, None, theme)
                            .h(px(36.0))
                            .px(px(16.0))
                            .when(busy, |this| this.opacity(0.6))
                            .when(!busy, |this| this.on_click(cx.listener(|this, _, _, cx| this.mcp_add(cx)))),
                    )),
            )
    }

    /// Edit's Kept: the names of the headers and environment variables the edit keeps (never
    /// their values), each with a way to clear it; or that they aren't kept for a new address.
    fn mcp_kept(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let old = self.mcp.editing.as_ref()?;
        if old.transport.env.is_empty() && old.transport.headers.is_empty() {
            return None;
        }
        let typed = mcp::parse_add(&self.mcp.add_target.read(cx).text()).ok();
        let (headers, env) = typed.as_ref().map_or((false, false), |spec| mcp::may_keep(&old.transport, &spec.transport));
        let mut chips: Vec<AnyElement> = Vec::new();
        let chip = |ix: usize, name: String, header: bool, cx: &mut Context<Self>| {
            let id = if header { "mcp-kept-header" } else { "mcp-kept-env" };
            let gone = name.clone();
            div()
                .h(px(28.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.5))
                .text_color(theme.foreground)
                .child(name.clone())
                .child(probed(
                    format!("{id}-{ix}"),
                    div()
                        .id((id, ix))
                        .size(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|this| this.bg(brand::panel_raised()))
                        .child(icon(X).size(px(12.0)).text_color(theme.muted_foreground))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if header {
                                this.mcp.kept_headers.retain(|kept| kept != &gone);
                            } else {
                                this.mcp.kept_env.retain(|kept| kept != &gone);
                            }
                            cx.notify();
                        })),
                ))
                .into_any_element()
        };
        if headers {
            for (ix, name) in self.mcp.kept_headers.clone().into_iter().enumerate() {
                chips.push(chip(ix, name, true, cx));
            }
        }
        if env {
            for (ix, name) in self.mcp.kept_env.clone().into_iter().enumerate() {
                chips.push(chip(ix, name, false, cx));
            }
        }
        let help = |text: String| div().text_size(px(12.0)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text);
        // What the new address or command doesn't get, by name, to type again.
        let dropped = typed.as_ref().map_or_else(|| mcp::dropped_keys(&old.transport, &mcp::Transport::default()), |spec| mcp::dropped_keys(&old.transport, &spec.transport));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_size(px(12.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(t!("mcp.kept_title").to_string()))
                .when(!chips.is_empty(), |this| this.child(div().flex().flex_wrap().gap(px(6.0)).children(chips)).child(help(t!("mcp.kept_help").into())))
                .when(!dropped.is_empty(), |this| this.child(probed("mcp-dropped", help(t!("mcp.kept_dropped", keys = dropped.join(", ")).into()).flex_1().min_w_0())))
                .child(div().h(px(10.0))),
        )
    }

    /// Opens Add server, or Edit for `server` (its address and name filled in).
    pub(in crate::shell) fn mcp_open_add(&mut self, server: Option<Server>, window: &mut Window, cx: &mut Context<Self>) {
        let (target, name, only) = match &server {
            Some(server) => (server.transport.target(), server.name.clone(), matches!(server.scope, Scope::Local(_))),
            None => (String::new(), String::new(), false),
        };
        self.mcp.adding = true;
        self.mcp.editing = server;
        self.mcp.name_typed = false;
        self.mcp.only_project = only;
        self.mcp.kept_env = self.mcp.editing.iter().flat_map(|server| server.transport.env.keys().cloned()).collect();
        self.mcp.kept_headers = self.mcp.editing.iter().flat_map(|server| server.transport.headers.iter().map(|header| mcp::header_name(header).to_string())).collect();
        self.mcp.error = None;
        self.mcp.notice = None;
        self.mcp.add_target.update(cx, |input, cx| input.set_text(target, window, cx));
        self.mcp.add_name.update(cx, |input, cx| input.set_text(name, window, cx));
        window.focus(&gpui::Focusable::focus_handle(self.mcp.add_target.read(cx), cx), cx);
        cx.notify();
    }

    fn mcp_close_add(&mut self, cx: &mut Context<Self>) {
        self.mcp.adding = false;
        self.mcp.editing = None;
        self.mcp.error = None;
        cx.notify();
    }

    /// Add (or Save): `claude mcp add` (`codex mcp add` for a Codex session), for every project
    /// or only the session's folder; an edit removes the old one first.
    pub(in crate::shell) fn mcp_add(&mut self, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let session = self.mcp_session(cx).unwrap_or_else(McpSession::home);
        let target = self.mcp.add_target.read(cx).text().to_string();
        let name = self.mcp.add_name.read(cx).text().trim().to_string();
        let mut spec = match mcp::parse_add(&target) {
            Ok(spec) => spec,
            Err(error) => {
                self.mcp.error = Some(error);
                cx.notify();
                return;
            },
        };
        if !name.is_empty() {
            spec.name = name;
        }
        if spec.name.is_empty() {
            self.mcp.error = Some(t!("mcp.err_name").into());
            cx.notify();
            return;
        }
        let scope = if self.mcp.only_project { "local".to_string() } else { spec.scope.clone().filter(|scope| scope == "user" || scope == "local").unwrap_or_else(|| "user".into()) };
        let old = self.mcp.editing.clone();
        // An edit keeps what the form doesn't show (its secrets) only for the same server, and
        // only those still listed under Kept.
        if let Some(old) = &old {
            let (headers, env) = mcp::may_keep(&old.transport, &spec.transport);
            if headers && spec.transport.headers.is_empty() {
                spec.transport.headers = old.transport.headers.iter().filter(|header| self.mcp.kept_headers.iter().any(|name| name == mcp::header_name(header))).cloned().collect();
            }
            if env && spec.transport.env.is_empty() {
                spec.transport.env = old.transport.env.iter().filter(|(key, _)| self.mcp.kept_env.contains(key)).map(|(key, value)| (key.clone(), value.clone())).collect();
            }
        }
        let folder = session.cwd.clone();
        let server = Server { name: spec.name.clone(), scope: Scope::User, transport: spec.transport.clone(), agents: vec![session.agent], status: Status::Unknown };
        // Add goes into every installed agent; Edit changes it where it is.
        let plan = match &old {
            Some(old) => mcp::edit_plan(old, &server, &scope, &folder, &home()),
            None => mcp::add_plan(&server, &scope, &folder, &home(), &self.mcp.installed),
        };
        let shown = server.display();
        self.mcp.changing = Some(spec.name.clone());
        self.mcp.error = None;
        self.mcp.results.clear();
        cx.notify();
        let added = spec.name.clone();
        let job = cx.background_spawn(async move { mcp::run_plan(&plan, &mcp::find) });
        cx.spawn(async move |this, cx| {
            let results = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.changing = None;
                let any = results.iter().any(|added| added.result.is_ok());
                if any {
                    let now = loomfox_core::time::now_secs();
                    this.mcp.seen.first.insert(added.clone(), now);
                    this.mcp.seen.changed.insert(added.clone(), now);
                    if let Err(error) = this.mcp.seen.save() {
                        eprintln!("loomfox: could not keep the MCP server added: {error}");
                    }
                    this.mcp.adding = false;
                    this.mcp.editing = None;
                    this.mcp.notice = Some(t!("mcp.done_added", name = shown).into());
                    this.mcp.add_target.update(cx, |input, cx| input.prefill("", cx));
                    this.mcp.add_name.update(cx, |input, cx| input.prefill("", cx));
                    this.mcp_reload_all(cx);
                } else if let [only] = results.as_slice()
                    && let Err(error) = &only.result
                {
                    this.mcp.error = Some(error.clone());
                }
                this.mcp.results = results;
                cx.notify();
            });
        })
        .detach();
    }

    /// Remove: `claude mcp remove` (or Codex's) from where it was set up.
    pub(in crate::shell) fn mcp_remove(&mut self, server: Server, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() || !server.scope.editable() {
            return;
        }
        let cwd = server.scope.folder().map(Path::to_path_buf).unwrap_or_else(home);
        let shown = server.display();
        self.mcp.changing = Some(server.name.clone());
        self.mcp.error = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            for agent in &server.agents {
                let args = match agent {
                    Agent::Claude => mcp::claude_remove_args(&server),
                    Agent::Codex => vec!["mcp".into(), "remove".into(), server.name.clone()],
                };
                let out = mcp::run(*agent, &args, &cwd, mcp::CHANGE_TIMEOUT)?;
                if !out.ok() {
                    return Err(out.said());
                }
            }
            Ok(())
        });
        self.mcp_after(job, t!("mcp.done_removed", name = shown).into(), cx);
    }

    /// Use in: the server moved between every project (user scope) and only `folder` (local
    /// scope), by removing it and adding it again there.
    pub(in crate::shell) fn mcp_move(&mut self, server: Server, only: bool, folder: PathBuf, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() || !server.scope.editable() || !server.in_claude() {
            return;
        }
        let shown = server.display();
        self.mcp.changing = Some(server.name.clone());
        cx.notify();
        let change = mcp::move_change(&server, only, &folder, &home());
        let job = cx.background_spawn(async move { mcp::run_change(&change, &mcp::find).map(|_| ()) });
        self.mcp_after(job, t!("mcp.done_added", name = shown).into(), cx);
    }

    /// Sign out: `claude mcp logout`.
    pub(in crate::shell) fn mcp_sign_out(&mut self, server: Server, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let shown = server.display();
        self.mcp.changing = Some(server.name.clone());
        cx.notify();
        let job = cx.background_spawn(async move {
            let out = mcp::run(Agent::Claude, &["mcp".into(), "logout".into(), server.name.clone()], &home(), mcp::CHANGE_TIMEOUT)?;
            if out.ok() { Ok(()) } else { Err(out.said()) }
        });
        self.mcp_after(job, t!("mcp.done_signed_out", name = shown).into(), cx);
    }

    /// Add to Codex, or to Claude Code: the same server in the other agent.
    pub(in crate::shell) fn mcp_copy_to(&mut self, server: Server, agent: Agent, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let shown = server.display();
        self.mcp.changing = Some(server.name.clone());
        self.mcp.results.clear();
        cx.notify();
        let target = mcp::Target::of(agent);
        let change = mcp::copy_change(&server, target, &home());
        // Its secrets don't go on Codex's command line: the line names what to set there.
        let job = cx.background_spawn(async move { vec![mcp::Added { target, result: mcp::run_change(&change, &mcp::find) }] });
        cx.spawn(async move |this, cx| {
            let results = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.changing = None;
                if results.iter().any(|added| added.result.is_ok()) {
                    this.mcp.notice = Some(t!("mcp.done_added", name = shown).into());
                    this.mcp_reload_all(cx);
                }
                this.mcp.results = results;
                cx.notify();
            });
        })
        .detach();
    }

    /// When a change ends: what it said, and every list read again.
    fn mcp_after(&mut self, job: gpui::Task<Result<(), String>>, done: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.changing = None;
                match result {
                    Ok(()) => {
                        this.mcp.notice = Some(done);
                        this.mcp.error = None;
                        this.mcp_reload_all(cx);
                    },
                    Err(error) => this.mcp.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // Why it stopped.

    /// Opens why `server` stopped, without starting anything: the command it would run and
    /// where, to ask first, or why Loomfox won't start it ([`mcp::why_gate`]).
    pub(in crate::shell) fn mcp_why_open(&mut self, server: &Server, cx: &mut Context<Self>) {
        let gate = mcp::why_gate(&home(), server).map_err(|refused| refused_words(&refused));
        self.mcp.why_gate.insert(mcp::server_key(server), gate);
        cx.notify();
    }

    /// Starts `server`'s command to see why it stops: only what you were shown (`asked`), in
    /// its own folder, and only while [`mcp::why_gate`] still gives exactly that. Anything else
    /// shows the question again.
    pub(in crate::shell) fn mcp_why(&mut self, server: &Server, asked: &mcp::WhyRun, cx: &mut Context<Self>) {
        let key = mcp::server_key(server);
        if mcp::why_gate(&home(), server).as_ref() != Ok(asked) {
            self.mcp.why.remove(&key);
            self.mcp_why_open(server, cx);
            return;
        }
        if !self.mcp.probing.insert(key.clone()) {
            return;
        }
        cx.notify();
        let (server, asked) = (server.clone(), asked.clone());
        let job = cx.background_spawn(async move { mcp::why_checked(&home(), &server, &asked, WHY_WAIT) });
        cx.spawn(async move |this, cx| {
            let why = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.probing.remove(&key);
                match why {
                    Ok(why) => {
                        this.mcp.why.insert(key, why);
                    },
                    Err(refused) => {
                        this.mcp.why.remove(&key);
                        this.mcp.why_gate.insert(key, Err(refused_words(&refused)));
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    // Signing in.

    /// Sign in: `claude mcp login <name>` in a terminal of its own (it wants one); it opens the
    /// browser, you sign in there, and it ends when it is done. Loomfox only watches.
    pub(in crate::shell) fn mcp_sign_in(&mut self, name: String, cwd: PathBuf, cx: &mut Context<Self>) {
        if self.mcp.signin.is_some() {
            return;
        }
        let Some(program) = mcp::find(Agent::Claude.id()) else {
            self.mcp.error = Some(t!("mcp.not_installed", agent = Agent::Claude.name()).into());
            cx.notify();
            return;
        };
        let mut env = std::collections::HashMap::new();
        env.insert("PATH".to_string(), loomfox_agents::catalog::agent_path());
        let spec = loomfox_term::SpawnSpec {
            program: program.to_string_lossy().into_owned(),
            args: vec!["mcp".into(), "login".into(), name.clone()],
            cwd: cwd.clone(),
            env,
            title: None,
        };
        let mut pty = match loomfox_term::HostPty::spawn(&spec, loomfox_term::GridSize { cols: 200, ..Default::default() }) {
            Ok(pty) => pty,
            Err(error) => {
                self.mcp.error = Some(t!("mcp.signin_failed", error = error.to_string()).into());
                cx.notify();
                return;
            },
        };
        let output = Arc::new(Mutex::new(String::new()));
        let done = Arc::new(Mutex::new(None));
        if let Ok(mut reader) = pty.output() {
            let output = output.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                while let Ok(n) = std::io::Read::read(&mut reader, &mut buffer) {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut text) = output.lock() {
                        text.push_str(&String::from_utf8_lossy(&buffer[..n]));
                    }
                }
            });
        }
        if let Some(exit) = pty.take_exit() {
            let done = done.clone();
            std::thread::spawn(move || {
                let code = exit.wait();
                if let Ok(mut done) = done.lock() {
                    *done = Some(code);
                }
            });
        }
        let process = pty.process();
        self.mcp.error = None;
        self.mcp.notice = None;
        self.mcp.signin = Some(SignIn { name: name.clone(), cwd, output, process, _pty: pty });
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let finished = done.lock().ok().and_then(|done| *done);
                let gone = this
                    .update(cx, |this, cx| {
                        let Some(signin) = this.mcp.signin.as_ref().filter(|signin| signin.name == name) else { return true };
                        // Its address shows as soon as it is printed.
                        cx.notify();
                        let Some(code) = finished else { return false };
                        // Let the last output land.
                        let said = strip_escapes(&signin.said());
                        let cwd = signin.cwd.clone();
                        this.mcp.signin = None;
                        if code == Some(0) || mcp::signed_in(&said) {
                            let now = loomfox_core::time::now_secs();
                            this.mcp.seen.changed.insert(name.clone(), now);
                            if let Err(error) = this.mcp.seen.save() {
                                eprintln!("loomfox: could not keep the sign-in: {error}");
                            }
                            this.mcp_load(Some(cwd), true, cx);
                            this.mcp_reload_all(cx);
                        } else {
                            let last = said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("").trim().to_string();
                            this.mcp.error = Some(t!("mcp.signin_failed", error = last).into());
                        }
                        true
                    })
                    .unwrap_or(true);
                if gone {
                    break;
                }
            }
        })
        .detach();
    }

    fn mcp_cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(signin) = self.mcp.signin.take() {
            signin.process.hang_up();
            let process = signin.process.clone();
            // Kill it if it stays after the hang-up.
            cx.background_spawn(async move {
                std::thread::sleep(Duration::from_millis(800));
                process.kill();
            })
            .detach();
        }
        cx.notify();
    }

    // Restarting.

    /// Restart and continue once the agent stops working; kept here, so leaving the tab
    /// doesn't drop it.
    pub(in crate::shell) fn mcp_restart_when_idle(&mut self, file: PathBuf, view: Entity<TerminalView>, name: String, cx: &mut Context<Self>) {
        self.mcp.asking = None;
        if self.mcp.when_idle.insert(file.clone(), name.clone()).is_some() {
            cx.notify();
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let go = this
                    .update(cx, |this, cx| {
                        if !this.mcp.when_idle.contains_key(&file) {
                            return Some(false);
                        }
                        let status = view.read(cx).status();
                        if status == SessionStatus::Working {
                            return None;
                        }
                        this.mcp.when_idle.remove(&file);
                        Some(true)
                    })
                    .unwrap_or(Some(false));
                match go {
                    None => continue,
                    Some(true) => {
                        let _ = this.update(cx, |this, cx| this.mcp_restart(view.clone(), name.clone(), cx));
                        break;
                    },
                    Some(false) => break,
                }
            }
        })
        .detach();
    }

    /// Restart and continue: the session's agent stopped and started again in its place on its
    /// own conversation ([`loomfox_host::recover::stop_for_restart`]), shown in the same tab.
    pub(in crate::shell) fn mcp_restart(&mut self, view: Entity<TerminalView>, name: String, cx: &mut Context<Self>) {
        let Some(file) = view.read(cx).session_path().map(Path::to_path_buf) else { return };
        if !self.mcp.restarting.insert(file.clone()) {
            return;
        }
        self.mcp.error = None;
        let host = crate::host::shared();
        let key = view.read(cx).host_key();
        let (host, id) = match (host, key) {
            (Some(host), Some((pid, id))) if pid == host.host_pid => (host, id),
            _ => {
                self.mcp.restarting.remove(&file);
                self.mcp.error = Some(t!("mcp.restart_failed", error = t!("term.session_ended")).into());
                cx.notify();
                return;
            },
        };
        cx.notify();
        let specs = self.agents.specs.clone();
        let job = cx.background_spawn({
            let (host, file) = (host.clone(), file.clone());
            async move { loomfox_host::recover::stop_for_restart(&host, &file, id, &specs) }
        });
        cx.spawn(async move |this, cx| {
            let stopped = job.await;
            // The old program's end reaches the tab before the new one is shown in it.
            for _ in 0..30 {
                let ended = this.update(cx, |_, cx| view.read(cx).exit().is_some()).unwrap_or(true);
                if ended || stopped.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.mcp.restarting.remove(&file);
                let started = stopped.and_then(|restart| loomfox_host::recover::start_restarted(&host, &file, restart, loomfox_term::GridSize::default()));
                match started {
                    Ok((terminal, info, _)) => {
                        // Not ended again by a settle before the host next lists it.
                        crate::data::host_session_started(&file);
                        // The host's new session is this tab's, never a second tab of its own.
                        this.seen_sessions.insert((host.host_pid, info.id));
                        view.update(cx, |view, cx| view.resume_with(&host, terminal, &info, cx));
                        this.mcp.seen.restarted.insert(file.to_string_lossy().into_owned(), loomfox_core::time::now_secs());
                        if let Err(error) = this.mcp.seen.save() {
                            eprintln!("loomfox: could not keep the restart: {error}");
                        }
                        this.mcp.toast = Some((name.clone(), Instant::now()));
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(TOAST_FOR + Duration::from_millis(100)).await;
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    },
                    Err(error) => this.mcp.error = Some(t!("mcp.restart_failed", error = error).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open agent sessions in this window that started before `server` was added or signed in
    /// to, for Settings' row: each one's tab and title.
    pub(in crate::shell) fn mcp_sessions_before(&self, server: &Server, cx: &gpui::App) -> Vec<(Entity<TerminalView>, String)> {
        let mut found = Vec::new();
        for layout in self.tab_sets.values() {
            for tab in layout.tabs() {
                let Some(view) = tab.terminal() else { continue };
                let read = view.read(cx);
                let agent = match read.launch() {
                    Launch::Agent(spec) => agent_of(&spec.id),
                    Launch::Shell => None,
                };
                if !agent.is_some_and(|agent| server.agents.contains(&agent)) || read.exit().is_some() {
                    continue;
                }
                let Some(file) = read.session_path() else { continue };
                let started = mcp::session_started(file).unwrap_or_else(|| read.opened());
                if self.mcp.seen.after_start(server, self.mcp.seen.session_start(file, started)) {
                    found.push((view.clone(), read.title()));
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_output_is_read_without_its_escapes() {
        let raw = "\u{1b}[1mOpening\u{1b}[0m browser: \u{1b}]8;;https://x\u{7}https://mcp.notion.com/authorize?a=1\u{1b}]8;;\u{7}\r\n";
        let text = strip_escapes(raw);
        assert!(text.contains("https://mcp.notion.com/authorize?a=1"), "{text}");
        assert_eq!(mcp::auth_url(&text).as_deref(), Some("https://mcp.notion.com/authorize?a=1"));
    }
}
