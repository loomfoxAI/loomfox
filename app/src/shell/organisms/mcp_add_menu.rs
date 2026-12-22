//! Add server's menu in the MCP servers tab: Paste a URL or command (the add form), Use a
//! connected account (the servers claude.ai gives Claude Code, with Sign in) and Import from
//! another app (the MCP servers Codex, Cursor, Claude Desktop and VS Code have that this agent
//! doesn't, added through the agent's own command). Only reads the other apps' files.

use gpui::{AnyElement, Context, Div, FontWeight, MouseDownEvent, SharedString, div, prelude::*, px, rgb};
use loomfox_agents::mcp::{self, Agent, Scope, Status};

use crate::shell::Shell;
use crate::shell::organisms::mcp_panel::{FRESH_SECS, McpSession, Pane, home, pill_button};
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{BLOCKS, CHEVRON_LEFT, CIRCLE_FADING_PLUS, DOWNLOAD, EXTERNAL_LINK, LINK, icon};
use crate::tokens::theme::Theme;
use crate::ui::checkbox::Checkbox;
use crate::ui::scroll_area::ScrollArea;

/// Where claude.ai's connectors are set up.
const CLAUDE_AI_CONNECTORS: &str = "https://claude.ai/settings/connectors";

impl Shell {
    pub(in crate::shell) fn mcp_toggle_add_menu(&mut self, cx: &mut Context<Self>) {
        self.mcp.add_menu = !self.mcp.add_menu;
        self.mcp.title_menu = false;
        if self.mcp.add_menu {
            self.mcp_find_imports(cx);
        }
        cx.notify();
    }

    /// Reads the other apps' settings for what this agent doesn't have yet, off the UI thread
    /// (`~/.claude.json` can be large).
    fn mcp_find_imports(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.mcp_session(cx) else { return };
        let have = self.mcp_servers_for(&session);
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { mcp::find_imports(&mcp::Places::of(&home()), session.agent, &have) }).await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.imports = found;
                this.mcp.import_off.clear();
                cx.notify();
            });
        })
        .detach();
    }

    fn mcp_open_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.mcp.add_menu = false;
        self.mcp.pane = pane;
        self.mcp.error = None;
        self.mcp.notice = None;
        if pane == Pane::Import {
            self.mcp_find_imports(cx);
        }
        cx.notify();
    }

    fn mcp_close_pane(&mut self, cx: &mut Context<Self>) {
        self.mcp.pane = Pane::List;
        cx.notify();
    }

    /// The menu under Add server.
    pub(in crate::shell) fn mcp_add_menu(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.mcp.add_menu {
            return None;
        }
        let servers = self.mcp_servers_for(session);
        let accounts: Vec<_> = servers.iter().filter(|server| server.scope == Scope::ClaudeAi).collect();
        let ready = accounts.iter().filter(|server| server.status == Status::Connected).count();
        let waiting = accounts.len() - ready;
        let item = |id: &'static str, glyph: &'static [u8], title: String, line: String, side: Option<String>, on: fn(&mut Shell, &mut gpui::Window, &mut Context<Shell>)| {
            probed(
                id,
                div()
                    .id(id)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(10.0))
                    .py(px(9.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|this| this.bg(rgb(0x1f1f22)))
                    .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
                    .child(
                        div()
                            .flex_none()
                            .size(px(30.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .child(icon(glyph).size(px(14.0)).text_color(theme.muted_foreground)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(div().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(title))
                            .child(div().text_size(px(12.0)).line_height(px(17.0)).text_color(theme.muted_foreground).child(line)),
                    )
                    .when_some(side, |this, side| {
                        this.child(div().flex_none().text_size(px(12.0)).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(side))
                    }),
            )
        };
        let accounts_line = match (session.agent, accounts.is_empty(), waiting) {
            (Agent::Codex, _, _) => t!("mcp.menu_accounts_codex").to_string(),
            (_, true, _) => t!("mcp.menu_accounts_none").to_string(),
            (_, false, 0) => t!("mcp.menu_accounts_ready", ready = ready).to_string(),
            (_, false, waiting) => t!("mcp.menu_accounts_waiting", ready = ready, waiting = waiting).to_string(),
        };
        let found = self.mcp.imports.len();
        let menu = div()
            .id("mcp-add-menu")
            .w_full()
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.mcp.add_menu = false;
                cx.notify();
            }))
            .child(item("mcp-menu-paste", LINK, t!("mcp.menu_paste").into(), t!("mcp.menu_paste_help").into(), None, |this, window, cx| {
                this.mcp.add_menu = false;
                this.mcp_open_add(None, window, cx);
            }))
            .child(item(
                "mcp-menu-plugin",
                BLOCKS,
                t!("mcp.menu_plugin").into(),
                t!("mcp.menu_plugin_help").into(),
                Some(t!("mcp.browse").into()),
                |this, _, cx| this.plugins_open(cx),
            ))
            .child(item(
                "mcp-menu-accounts",
                CIRCLE_FADING_PLUS,
                t!("mcp.menu_accounts").into(),
                accounts_line,
                (!accounts.is_empty()).then(|| accounts.len().to_string()),
                |this, _, cx| this.mcp_open_pane(Pane::Accounts, cx),
            ))
            .child(item(
                "mcp-menu-import",
                DOWNLOAD,
                t!("mcp.menu_import").into(),
                t!("mcp.menu_import_help").into(),
                Some(t!("mcp.found", count = found).into()),
                |this, _, cx| this.mcp_open_pane(Pane::Import, cx),
            ))
            .child(div().mx(px(10.0)).mt(px(4.0)).h(px(1.0)).bg(theme.border))
            .child(
                div()
                    .px(px(10.0))
                    .pt(px(8.0))
                    .pb(px(6.0))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(theme.muted_foreground)
                    .child(t!("mcp.menu_foot", agents = self.mcp_agents_line()).to_string()),
            );
        // Last in the tab's (relative) box: it paints over the list and takes the clicks. The
        // full-width holder gives the text a width to wrap in.
        Some(div().absolute().top(px(48.0)).left_0().w_full().px(px(10.0)).child(menu).into_any_element())
    }

    /// A pane's head: Back and its title.
    fn mcp_pane_head(&self, title: String, theme: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .px_4()
            .pt(px(14.0))
            .pb(px(8.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(probed(
                "mcp-pane-back",
                div().id("mcp-pane-back").cursor_pointer().child(icon(CHEVRON_LEFT).size(px(16.0)).text_color(theme.muted_foreground)).on_click(cx.listener(|this, _, _, cx| this.mcp_close_pane(cx))),
            ))
            .child(div().text_size(px(15.0)).font_weight(FontWeight::BOLD).text_color(brand::done()).child(title))
    }

    /// Use a connected account: claude.ai's servers as the list shows them, each with Sign in
    /// when it waits for one, and where to add more.
    pub(in crate::shell) fn mcp_accounts_pane(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let servers = self.mcp_servers_for(session);
        let now = loomfox_core::time::now_secs();
        let start = session.start;
        let mut rows: Vec<AnyElement> = servers
            .iter()
            .filter(|server| server.scope == Scope::ClaudeAi)
            .enumerate()
            .map(|(ix, server)| {
                let fresh = self.mcp.seen.just_added(server, now, FRESH_SECS);
                let after = start.is_some_and(|start| self.mcp.seen.after_start(server, start));
                self.mcp_server_row(ix, server, session, fresh, after, theme, cx)
            })
            .collect();
        let quiet = |text: String| div().px_4().py_3().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text);
        if session.agent == Agent::Codex {
            rows.push(quiet(t!("mcp.accounts_codex").into()).into_any_element());
        } else if rows.is_empty() {
            rows.push(quiet(t!("mcp.accounts_none").into()).into_any_element());
        }
        if let Some(error) = &self.mcp.error {
            rows.push(div().px_4().py_2().text_size(px(12.0)).text_color(brand::apricot()).child(error.clone()).into_any_element());
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.mcp_pane_head(t!("mcp.menu_accounts").into(), theme, cx))
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(t!("mcp.accounts_help").to_string()))
                    .child(div().flex().child(probed(
                        "mcp-accounts-open",
                        pill_button("mcp-accounts-open", t!("mcp.accounts_open").into(), false, Some(EXTERNAL_LINK), theme).on_click(|_, _, cx| cx.open_url(CLAUDE_AI_CONNECTORS)),
                    ))),
            )
            .child(div().flex_none().h(px(1.0)).bg(theme.border))
            .child(ScrollArea::new("mcp-accounts-scroll").flex_1().min_h_0().child(div().flex().flex_col().children(rows)))
            .into_any_element()
    }

    /// Import from another app: what each app has, ticked, and Import.
    pub(in crate::shell) fn mcp_import_pane(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let found = &self.mcp.imports;
        let picked = (0..found.len()).filter(|ix| !self.mcp.import_off.contains(ix)).count();
        let busy = self.mcp.changing.is_some();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut last_app = None;
        for (ix, item) in found.iter().enumerate() {
            if last_app != Some(item.app) {
                last_app = Some(item.app);
                rows.push(div().px_4().pt(px(14.0)).pb(px(4.0)).text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(item.app.name()).into_any_element());
            }
            let on = !self.mcp.import_off.contains(&ix);
            let connector = loomfox_core::worker::Connector { id: item.name.clone(), name: mcp::pretty(&item.name), url: item.transport.url.clone(), ..Default::default() };
            rows.push(
                probed(
                    format!("mcp-import-{ix}"),
                    div()
                        .id(("mcp-import", ix))
                        .w_full()
                        .px_4()
                        .py(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(|this| this.bg(rgb(0x141416)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.mcp.import_off.remove(&ix) {
                                this.mcp.import_off.insert(ix);
                            }
                            cx.notify();
                        }))
                        .child(Checkbox::new(SharedString::from(format!("mcp-import-box-{ix}")), on))
                        .child(crate::shell::atoms::logos::connector_logo(&connector, 24.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(item.name.clone()))
                                .child(div().truncate().text_size(px(12.0)).text_color(theme.muted_foreground).child(item.transport.target())),
                        ),
                )
                .into_any_element(),
            );
        }
        let quiet = |text: String| div().px_4().py_3().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text);
        if found.is_empty() {
            rows.push(quiet(t!("mcp.import_none", agent = session.agent.name()).into()).into_any_element());
        }
        if let Some(error) = &self.mcp.error {
            rows.push(div().px_4().py_2().text_size(px(12.0)).text_color(brand::apricot()).child(error.clone()).into_any_element());
        }
        let label = if busy { t!("mcp.adding").to_string() } else { t!("mcp.import_go", count = picked).to_string() };
        let foot = div()
            .flex_none()
            .px_4()
            .py(px(12.0))
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(probed("mcp-import-cancel", pill_button("mcp-import-cancel", t!("mcp.cancel").into(), false, None, theme).on_click(cx.listener(|this, _, _, cx| this.mcp_close_pane(cx)))))
            .child(probed(
                "mcp-import-go",
                pill_button("mcp-import-go", label.into(), picked > 0 && !busy, None, theme)
                    .when(picked == 0 || busy, |this| this.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, cx| this.mcp_import(cx))),
            ));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.mcp_pane_head(t!("mcp.menu_import").into(), theme, cx))
            .child(div().flex_none().px_4().pb(px(10.0)).text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(t!("mcp.import_help", agent = session.agent.name()).to_string()))
            .child(div().flex_none().h(px(1.0)).bg(theme.border))
            .child(ScrollArea::new("mcp-import-scroll").flex_1().min_h_0().child(div().flex().flex_col().pb_2().children(rows)))
            .when(!found.is_empty(), |this| this.child(foot))
            .into_any_element()
    }

    /// Adds the ticked servers to the session's agent, one after another, for all projects.
    fn mcp_import(&mut self, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let Some(session) = self.mcp_session(cx) else { return };
        let picked: Vec<mcp::Found> = self.mcp.imports.iter().enumerate().filter(|(ix, _)| !self.mcp.import_off.contains(ix)).map(|(_, found)| found.clone()).collect();
        if picked.is_empty() {
            return;
        }
        let agent = session.agent;
        let count = picked.len();
        self.mcp.changing = Some(String::new());
        self.mcp.error = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let mut failed = Vec::new();
            for found in &picked {
                // Into Codex without secret values, which it would take only as arguments.
                match mcp::run_change(&mcp::import_change(found, agent, &home()), &mcp::find) {
                    Ok(missing) if missing.is_empty() => {},
                    Ok(missing) => failed.push(t!("mcp.import_missing", name = found.name, agent = agent.name(), keys = missing.join(", ")).to_string()),
                    Err(error) => failed.push(format!("{}: {error}", found.name)),
                }
            }
            if failed.is_empty() { Ok(()) } else { Err(failed.join("\n")) }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.changing = None;
                match result {
                    Ok(()) => {
                        this.mcp.notice = Some(crate::i18n::count(count, "mcp.done_imported"));
                        this.mcp.pane = Pane::List;
                    },
                    Err(error) => this.mcp.error = Some(error),
                }
                this.mcp_reload_all(cx);
                this.mcp_find_imports(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
