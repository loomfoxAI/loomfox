//! Settings › Connectors: Bots (the company's connectors, as before) and Your agents, a table of
//! every MCP server set up in Claude Code and Codex on this Mac: where each is set up, where it
//! is used, how it is doing, and (opened) Use in, the other agent, Give to bots, the sessions
//! that started before it, Sign out and Remove. It reads and changes the servers as the MCP
//! servers tab does ([`crate::shell::organisms::mcp_panel`]).

use gpui::{AnyElement, Context, Div, FontWeight, Hsla, SharedString, div, prelude::*, px, rgb};
use loomfox_agents::mcp::{self, Agent, Scope, Server, Status};

use crate::shell::Shell;
use crate::shell::atoms::glyphs::Glyph;
use crate::shell::organisms::mcp_panel::{McpSession, home, pill_button, segmented, source_line};
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CIRCLE_CHECK, CIRCLE_HELP, CIRCLE_X, PLUS, ROTATE_CCW, SEARCH, icon};
use crate::tokens::theme::Theme;

/// The table's columns: Set up in, Use in, Status and the action, after Server's share.
const SET_UP_W: f32 = 150.0;
const USE_IN_W: f32 = 130.0;
const STATUS_W: f32 = 170.0;
const ACTION_W: f32 = 96.0;

impl Shell {
    /// Settings › Connectors: its heading, Bots | Your agents, and the tab shown.
    pub(in crate::shell) fn connectors_section(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let agents = self.mcp.agents_tab;
        let line: String = if agents {
            t!("mcp.agents_help").into()
        } else {
            "MCP servers your bots can be given, for this company. Give them to a bot on its Connectors tab.".into()
        };
        let head = div()
            .flex()
            .items_start()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Connectors"))
                    .child(div().max_w(px(700.0)).text_sm().text_color(theme.muted_foreground).child(line)),
            )
            .when(agents, |this| {
                this.child(probed(
                    "conn-agents-add",
                    pill_button("conn-agents-add", t!("mcp.add_server").into(), true, Some(PLUS), theme)
                        .h(px(36.0))
                        .px(px(16.0))
                        .on_click(cx.listener(|this, _, window, cx| this.mcp_open_add(None, window, cx))),
                ))
            });
        let tabs = div().flex().child(segmented(
            "conn-tab",
            [t!("mcp.tab_bots").into(), t!("mcp.tab_agents").into()],
            usize::from(agents),
            theme,
            cx.listener(|this: &mut Shell, ix: &usize, _, cx| {
                this.mcp.agents_tab = *ix == 1;
                if this.mcp.agents_tab {
                    this.mcp_load(None, false, cx);
                }
                cx.notify();
            }),
        ));
        let body = if agents { self.mcp_agents_page(theme, cx) } else { self.connectors_page(theme, cx) };
        div().w_full().flex().flex_col().gap_4().child(head).child(tabs).child(body).into_any_element()
    }

    fn mcp_agents_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let loaded = self.mcp.loaded.get(&home());
        let mut servers: Vec<Server> = loaded.map(|loaded| loaded.servers.clone()).unwrap_or_default();
        let now = loomfox_core::time::now_secs();
        let seen = &self.mcp.seen;
        mcp::sort(&mut servers, &|server: &Server| seen.just_added(server, now, 30 * 60));
        let connected = servers.iter().filter(|server| server.status == Status::Connected).count();
        let need = servers.iter().filter(|server| server.status.needs_you()).count();
        let query = self.mcp.table_search.read(cx).text().to_string();
        let filter = self.mcp.table_filter;
        let shown: Vec<&Server> = servers
            .iter()
            .filter(|server| mcp::matches(server, &query))
            .filter(|server| match filter {
                1 => server.status == Status::Connected,
                2 => server.status.needs_you(),
                _ => true,
            })
            .collect();
        let chip = |ix: usize, label: String, glyph: Option<(&'static [u8], Hsla)>, orange: bool, cx: &mut Context<Self>| {
            let on = filter == ix;
            probed(
                format!("conn-agents-filter-{ix}"),
                div()
                    .id(("conn-agents-filter", ix))
                    .h(px(28.0))
                    .px(px(11.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded_full()
                    .border_1()
                    .border_color(if orange { brand::fox_orange().opacity(0.6) } else { theme.border })
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_features(crate::tokens::fonts::numeric())
                    .cursor_pointer()
                    .text_color(if orange { brand::fox_orange() } else if on { theme.foreground } else { theme.muted_foreground })
                    .when(on, |this| this.bg(brand::panel_raised()))
                    .when_some(glyph, |this, (glyph, color)| this.child(icon(glyph).size(px(13.0)).text_color(color)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.table_filter = ix;
                        cx.notify();
                    })),
            )
        };
        let bar = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(chip(0, t!("mcp.all", count = servers.len()).into(), None, false, cx))
            .child(chip(1, t!("mcp.connected_count", count = connected).into(), Some((CIRCLE_CHECK, theme.muted_foreground)), false, cx))
            .child(chip(2, t!("mcp.need_you", count = need).into(), Some((CIRCLE_HELP, brand::fox_orange())), need > 0, cx))
            .child(div().flex_1())
            .child(
                div()
                    .w(px(266.0))
                    .h(px(34.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
                    .child(div().flex_1().min_w_0().child(probed("conn-agents-search", self.mcp.table_search.clone()))),
            );
        let add_card = self.mcp.adding.then(|| {
            let session = self.mcp_session(cx).unwrap_or_else(McpSession::home);
            div()
                .p_4()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(if self.mcp.editing.is_some() { t!("mcp.edit_server").to_string() } else { t!("mcp.add_server").to_string() }))
                .child(self.mcp_add_fields(&session, theme, cx))
        });
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .h(px(34.0))
            .px_4()
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(12.5))
            .text_color(theme.muted_foreground)
            .child(div().w(px(42.0)))
            .child(div().flex_1().child(t!("mcp.col_server").to_string()))
            .child(div().w(px(SET_UP_W)).child(t!("mcp.col_set_up").to_string()))
            .child(div().w(px(USE_IN_W)).child(t!("mcp.col_use_in").to_string()))
            .child(div().w(px(STATUS_W)).child(t!("mcp.col_status").to_string()))
            .child(div().w(px(ACTION_W)));
        let mut rows: Vec<AnyElement> = shown.iter().enumerate().map(|(ix, server)| self.mcp_table_row(ix, server, theme, cx)).collect();
        let loading = loaded.is_none_or(|loaded| loaded.loading);
        if rows.is_empty() {
            let text = if loading && servers.is_empty() {
                t!("mcp.loading").to_string()
            } else if servers.is_empty() {
                t!("mcp.none").to_string()
            } else {
                t!("mcp.none_found").to_string()
            };
            rows.push(div().px_4().py_4().text_sm().text_color(theme.muted_foreground).child(text).into_any_element());
        }
        let table = div().w_full().rounded(px(12.0)).border_1().border_color(theme.border).bg(rgb(0x121214)).overflow_hidden().child(header).children(rows);
        let notes = div()
            .flex()
            .flex_col()
            .gap_1()
            .children(loaded.and_then(|loaded| loaded.error.clone()).map(|error| div().text_xs().text_color(brand::apricot()).child(t!("mcp.list_error", error = error).to_string())))
            .children(self.mcp.error.clone().filter(|_| !self.mcp.adding).map(|error| div().text_xs().text_color(brand::apricot()).child(error)))
            .children(self.mcp.notice.clone().map(|notice| div().text_xs().text_color(theme.muted_foreground).child(notice)))
            .child(probed(
                "conn-agents-refresh",
                div()
                    .id("conn-agents-refresh")
                    .text_xs()
                    .text_color(if loading { theme.muted_foreground } else { brand::apricot() })
                    .when(!loading, |this| this.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.mcp_load(None, true, cx))))
                    .child(if loading { t!("mcp.loading").to_string() } else { t!("mcp.refresh").to_string() }),
            ));
        div().w_full().flex().flex_col().gap_4().child(bar).children(add_card).child(table).child(notes).into_any_element()
    }

    /// One row of the table, and when opened, what can be done with it.
    fn mcp_table_row(&self, ix: usize, server: &Server, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let key = loomfox_agents::mcp::server_key(server);
        let open = self.mcp.open.as_deref() == Some(key.as_str());
        let orange = brand::fox_orange();
        let host = server.transport.host();
        let line = match (&host, self.mcp.seen.just_added(server, loomfox_core::time::now_secs(), 30 * 60)) {
            (Some(host), true) => format!("{} · {host}", t!("mcp.added_now")),
            (Some(host), false) if server.scope.editable() => format!("{} · {host}", source_line(server)),
            _ => source_line(server),
        };
        let agents = div().w(px(SET_UP_W)).flex().items_center().gap(px(8.0)).children(server.agents.iter().map(|agent| crate::shell::atoms::logos::agent_glyph(agent.id(), agent.name(), 15.0)));
        let use_in = match &server.scope {
            Scope::Local(folder) | Scope::Project(folder) => folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            _ => t!("mcp.all_projects").to_string(),
        };
        let (glyph, word, color) = match server.status {
            Status::Connected => (CIRCLE_CHECK, t!("mcp.connected").to_string(), theme.muted_foreground),
            Status::NeedsAuth => (CIRCLE_HELP, t!("mcp.needs_signin").to_string(), orange),
            Status::Failed => (CIRCLE_X, t!("mcp.stopped").to_string(), theme.destructive),
            Status::Pending => (CIRCLE_HELP, t!("mcp.pending").to_string(), theme.muted_foreground),
            Status::NotChecked | Status::Unknown => (CIRCLE_HELP, t!("mcp.not_checked").to_string(), theme.muted_foreground),
        };
        let status = div().w(px(STATUS_W)).min_w_0().flex().items_center().gap(px(7.0)).text_size(px(13.0)).text_color(color).child(icon(glyph).size(px(13.0)).text_color(color)).child(div().truncate().child(word));
        let opens = key.clone();
        let toggle = move |this: &mut Shell, cx: &mut Context<Shell>| {
            this.mcp.open = if this.mcp.open.as_deref() == Some(opens.as_str()) { None } else { Some(opens.clone()) };
            cx.notify();
        };
        let action: AnyElement = if open {
            let toggle = toggle.clone();
            probed(
                format!("conn-agents-close-{ix}"),
                div()
                    .id(("conn-agents-close", ix))
                    .px_3()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(t!("mcp.close").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx))),
            )
        } else if self.mcp.signin.as_ref().is_some_and(|signin| signin.name == server.name) {
            crate::shell::glyph_mark(Glyph::Working, 14.0, format!("conn-agents-signing-{ix}"), theme, cx).into_any_element()
        } else {
            match server.status {
                Status::NeedsAuth => {
                    let name = server.name.clone();
                    // A server set up for one folder signs in from that folder.
                    let cwd = server.scope.folder().map(std::path::Path::to_path_buf).unwrap_or_else(home);
                    let fresh = self.mcp.seen.just_added(server, loomfox_core::time::now_secs(), 30 * 60);
                    probed(
                        format!("conn-agents-signin-{ix}"),
                        pill_button(("conn-agents-signin", ix), t!("mcp.sign_in").into(), fresh, None, theme)
                            .on_click(cx.listener(move |this, _, _, cx| this.mcp_sign_in(name.clone(), cwd.clone(), cx))),
                    )
                },
                Status::Failed => {
                    let toggle = toggle.clone();
                    let server = server.clone();
                    probed(
                        format!("conn-agents-why-{ix}"),
                        pill_button(("conn-agents-why", ix), t!("mcp.see_why").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                            toggle(this, cx);
                            this.mcp_why_open(&server, cx);
                        })),
                    )
                },
                _ => {
                    let toggle = toggle.clone();
                    probed(
                        format!("conn-agents-manage-{ix}"),
                        div()
                            .id(("conn-agents-manage", ix))
                            .px_3()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .child(t!("mcp.manage").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx))),
                    )
                },
            }
        };
        let row = div()
            .w_full()
            .flex()
            .items_center()
            .px_4()
            .py(px(14.0))
            .child(div().w(px(42.0)).child(crate::shell::atoms::logos::server_logo(server, 28.0)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::BOLD).child(server.display()))
                    .child(div().truncate().text_size(px(12.0)).text_color(theme.muted_foreground).child(line)),
            )
            .child(agents)
            .child(div().w(px(USE_IN_W)).truncate().text_size(px(13.0)).child(use_in))
            .child(status)
            .child(div().w(px(ACTION_W)).flex().justify_end().child(action));
        div()
            .w_full()
            .border_b_1()
            .border_color(theme.border)
            .child(probed(format!("conn-agents-row-{ix}"), row))
            .when(open, |this| this.child(self.mcp_table_open(server, theme, cx)))
            .into_any_element()
    }

    /// An opened row: Use in, the other agent, Give to bots, the sessions that started before
    /// it, and sign-out and removal (or who keeps it, for a plugin's or claude.ai's).
    fn mcp_table_open(&self, server: &Server, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let key = loomfox_agents::mcp::server_key(server);
        let line = |title: String, help: String, controls: Vec<AnyElement>| {
            div()
                .flex()
                .items_center()
                .gap_4()
                .py(px(12.0))
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::BOLD).child(title))
                        .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(help)),
                )
                .child(div().flex().flex_none().gap(px(8.0)).children(controls))
                .into_any_element()
        };
        let agent = if server.in_claude() { Agent::Claude } else { Agent::Codex };
        let mut lines: Vec<AnyElement> = Vec::new();
        // Why it stopped.
        if server.status == Status::Failed {
            let text = match self.mcp.why.get(&key) {
                Some(Some(stopped)) => {
                    let time = loomfox_core::time::local(stopped.at).hm;
                    let foot = match stopped.code {
                        Some(code) => t!("mcp.exit_at", code = code, time = time).to_string(),
                        None => t!("mcp.at", time = time).to_string(),
                    };
                    format!("{} · {foot}", stopped.error)
                },
                Some(None) => t!("mcp.started_fine").to_string(),
                _ if self.mcp.probing.contains(&key) => t!("mcp.checking_why").to_string(),
                // Not run: the command it would start and where, asked about first; or why it
                // won't be.
                None => match self.mcp.why_gate.get(&key) {
                    Some(Ok(run)) => format!("{} {} · {}", t!("mcp.why_ask"), run.command, t!("mcp.why_folder", folder = run.folder.display().to_string())),
                    Some(Err(refused)) => refused.clone(),
                    None => String::new(),
                },
            };
            let mut controls: Vec<AnyElement> = Vec::new();
            if let Some(Ok(asked)) = self.mcp.why_gate.get(&key)
                && !self.mcp.probing.contains(&key)
            {
                let (run, asked) = (server.clone(), asked.clone());
                let label = if self.mcp.why.contains_key(&key) { t!("mcp.try_again") } else { t!("mcp.why_run") };
                controls.push(probed("conn-agents-why-run", pill_button("conn-agents-why-run", label.into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.mcp_why(&run, &asked, cx)))));
            }
            lines.push(line(t!("mcp.stopped").to_string(), text, controls));
        }
        // Use in.
        if server.scope.editable()
            && let Some(row) = self.selected_row()
        {
            let project = self.project_of(row).map(|project| project.name.clone()).unwrap_or_default();
            let only = matches!(server.scope, Scope::Local(_));
            let target = server.clone();
            let folder = row.path.clone();
            lines.push(line(
                t!("mcp.use_in").to_string(),
                t!("mcp.use_in_help", agent = agent.name()).to_string(),
                vec![segmented(
                    "conn-agents-use-in",
                    [t!("mcp.all_projects").into(), t!("mcp.only", project = project).into()],
                    usize::from(only),
                    theme,
                    cx.listener(move |this: &mut Shell, ix: &usize, _, cx| {
                        let want_only = *ix == 1;
                        if want_only != only {
                            this.mcp_move(target.clone(), want_only, folder.clone(), cx);
                        }
                    }),
                )
                .into_any_element()],
            ));
        }
        // The other agent.
        let copy = |id: &'static str, label: SharedString, to: Agent, server: Server, cx: &mut Context<Self>| {
            probed(
                id,
                pill_button(id, label, false, None, theme).child(crate::shell::atoms::logos::agent_glyph(to.id(), to.name(), 13.0)).on_click(cx.listener(move |this, _, _, cx| this.mcp_copy_to(server.clone(), to, cx))),
            )
        };
        if server.in_claude() && !server.in_codex() {
            lines.push(line(t!("mcp.codex_missing").into(), t!("mcp.codex_missing_help").into(), vec![copy("conn-agents-to-codex", t!("mcp.add_to_codex").into(), Agent::Codex, server.clone(), cx)]));
        } else if server.in_codex() && !server.in_claude() {
            lines.push(line(t!("mcp.claude_missing").into(), t!("mcp.claude_missing_help").into(), vec![copy("conn-agents-to-claude", t!("mcp.add_to_claude").into(), Agent::Claude, server.clone(), cx)]));
        } else {
            lines.push(line(t!("mcp.both_have").into(), t!("mcp.both_have_help").into(), Vec::new()));
        }
        // Give to bots.
        let connector = server.connector();
        let company = self.current_company().map(|company| company.path.clone());
        let given = company.as_ref().is_some_and(|company| loomfox_core::worker::connectors(company).iter().any(|c| c.id == connector.id || (!c.url.is_empty() && c.url == connector.url)));
        if given {
            lines.push(line(t!("mcp.bots_have").into(), t!("mcp.bots_have_help").into(), Vec::new()));
        } else if company.is_some() {
            let shown = server.display();
            lines.push(line(
                t!("mcp.bots_missing").into(),
                t!("mcp.bots_missing_help").into(),
                vec![probed(
                    "conn-agents-give",
                    pill_button("conn-agents-give", t!("mcp.give_to_bots").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                        let connector = connector.clone();
                        // What Bots' Add MCP server does: the company's connector list.
                        this.ws_save(&shown, cx, move |co, _| loomfox_core::worker::add_connector(co, connector));
                        match this.ws.error.clone() {
                            Some(error) => this.mcp.error = Some(error),
                            None => this.mcp.notice = Some(t!("mcp.done_given", name = shown).into()),
                        }
                    })),
                )],
            ));
        }
        // Sessions that started before it.
        let before = self.mcp_sessions_before(server, cx);
        if !before.is_empty() {
            let names = before.iter().map(|(_, title)| title.clone()).collect::<Vec<_>>().join(", ");
            let views: Vec<_> = before.iter().map(|(view, _)| view.clone()).collect();
            let shown = server.display();
            lines.push(line(
                crate::i18n::count(before.len(), "mcp.sessions_before"),
                t!("mcp.sessions_before_help", names = names).into(),
                vec![probed(
                    "conn-agents-restart",
                    pill_button("conn-agents-restart", t!("mcp.restart_continue").into(), false, Some(ROTATE_CCW), theme).on_click(cx.listener(move |this, _, _, cx| {
                        for view in &views {
                            let working = view.read(cx).status() == loomfox_agents::SessionStatus::Working;
                            let file = view.read(cx).session_path().map(std::path::Path::to_path_buf);
                            match (working, file) {
                                (true, Some(file)) => this.mcp_restart_when_idle(file, view.clone(), shown.clone(), cx),
                                _ => this.mcp_restart(view.clone(), shown.clone(), cx),
                            }
                        }
                    })),
                )],
            ));
        }
        // Sign out and remove.
        match &server.scope {
            Scope::Plugin(_) => lines.push(line(t!("mcp.kept_by_plugin").into(), t!("mcp.kept_by_plugin_help").into(), Vec::new())),
            Scope::ClaudeAi => lines.push(line(t!("mcp.kept_by_claude_ai").into(), t!("mcp.kept_by_claude_ai_help").into(), Vec::new())),
            Scope::Listed => lines.push(line(t!("mcp.kept_listed").into(), t!("mcp.kept_listed_help").into(), Vec::new())),
            _ => {
                let remove = server.clone();
                let mut controls = Vec::new();
                let signed_in = server.in_claude() && server.transport.is_remote() && server.status == Status::Connected;
                if signed_in {
                    let out = server.clone();
                    controls.push(probed(
                        "conn-agents-sign-out",
                        pill_button("conn-agents-sign-out", t!("mcp.sign_out").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.mcp_sign_out(out.clone(), cx))),
                    ));
                }
                controls.push(probed(
                    "conn-agents-remove",
                    pill_button("conn-agents-remove", t!("mcp.remove").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.mcp_remove(remove.clone(), cx))),
                ));
                let (title, help) = if signed_in {
                    (t!("mcp.signed_in_with", agent = agent.name()).to_string(), t!("mcp.signed_in_help", agent = agent.name()).to_string())
                } else {
                    (t!("mcp.remove_title").to_string(), t!("mcp.remove_help", agent = agent.name()).to_string())
                };
                lines.push(line(title, help, controls));
            },
        }
        div().ml(px(58.0)).mr_4().pb(px(4.0)).flex().flex_col().children(lines)
    }
}
