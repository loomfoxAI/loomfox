//! The MCP servers tab's other view, Plugins: the title switches between them ("MCP servers ⌄"
//! opens a menu with both). Every plugin of the marketplaces Claude Code knows
//! ([`loomfox_agents::plugins`]), what each holds, which agents take it, and Install
//! (`claude plugin install`); Add marketplace (`claude plugin marketplace add`). Only Claude
//! Code has plugins: a plugin of MCP servers and skills alone suits every agent, the rest is
//! Claude Code's.

use gpui::{AnyElement, Context, FontWeight, Hsla, MouseDownEvent, div, prelude::*, px, rgb};
use loomfox_agents::mcp::{self, Agent};
use loomfox_agents::plugins::{self, Plugin};

use crate::shell::Shell;
use crate::shell::organisms::mcp_panel::{McpSession, Pane, home, pill_button};
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{CHECK, CHEVRON_DOWN, PLUS, SEARCH, X, icon};
use crate::tokens::theme::Theme;
use crate::ui::scroll_area::ScrollArea;

/// Installing clones the plugin: longer than a settings change.
const INSTALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// A hook event as the card says it.
fn hook_words(event: &str) -> String {
    match event {
        "PreToolUse" => t!("plugins.hook_before_tool").into(),
        "PostToolUse" => t!("plugins.hook_after_tool").into(),
        "UserPromptSubmit" => t!("plugins.hook_prompt").into(),
        "SessionStart" => t!("plugins.hook_start").into(),
        "Stop" | "SubagentStop" => t!("plugins.hook_stop").into(),
        other => other.to_string(),
    }
}

impl Shell {
    /// The view's title, which opens the switch.
    pub(in crate::shell) fn mcp_title_switch(&self, title: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        probed(
            "mcp-title",
            div()
                .id("mcp-title")
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(6.0))
                .ml(px(-6.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|this| this.bg(rgb(0x1d1d20)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.mcp.title_menu = !this.mcp.title_menu;
                    this.mcp.add_menu = false;
                    // For its installed count.
                    if this.mcp.title_menu {
                        this.plugins_load(cx);
                    }
                    cx.notify();
                }))
                .child(div().text_size(px(15.0)).font_weight(FontWeight::BOLD).text_color(brand::done()).child(title))
                .child(icon(CHEVRON_DOWN).size(px(13.0)).text_color(theme.muted_foreground)),
        )
    }

    /// The switch's menu: MCP servers (with how many need you) and Plugins (installed).
    pub(in crate::shell) fn mcp_title_menu(&self, session: &McpSession, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.mcp.title_menu {
            return None;
        }
        let servers = self.mcp_servers_for(session);
        let need = servers.iter().filter(|server| server.status.needs_you()).count();
        let installed = self.mcp.plugins.as_ref().map(|all| all.iter().filter(|plugin| plugin.installed).count());
        let server_count = if need > 0 { t!("plugins.switch_servers_need", count = servers.len(), need = need).to_string() } else { servers.len().to_string() };
        let plugin_count = installed.map(|count| t!("plugins.installed_count", count = count).to_string()).unwrap_or_default();
        let item = |id: &'static str, title: String, side: String, on: bool, plugins_view: bool, cx: &mut Context<Self>| {
            probed(
                id,
                div()
                    .id(id)
                    .w_full()
                    .h(px(34.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(on, |this| this.bg(rgb(0x1f1f22)))
                    .hover(|this| this.bg(rgb(0x1f1f22)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.title_menu = false;
                        this.mcp.plugins_view = plugins_view;
                        this.mcp.pane = Pane::List;
                        if plugins_view {
                            this.plugins_load(cx);
                        }
                        cx.notify();
                    }))
                    .child(div().w(px(14.0)).when(on, |this| this.child(icon(CHECK).size(px(13.0)).text_color(brand::fox_orange()))))
                    .child(div().flex_1().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(title))
                    .child(div().text_size(px(12.0)).font_features(crate::tokens::fonts::numeric()).text_color(theme.muted_foreground).child(side)),
            )
        };
        let plugins_view = self.mcp.plugins_view;
        let menu = div()
            .id("mcp-title-menu")
            .w(px(250.0))
            .p(px(5.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel_raised())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.mcp.title_menu = false;
                cx.notify();
            }))
            .child(item("mcp-switch-servers", t!("mcp.title").into(), server_count, !plugins_view, false, cx))
            .child(item("mcp-switch-plugins", t!("plugins.title").into(), plugin_count, plugins_view, true, cx));
        Some(div().absolute().top(px(44.0)).left(px(10.0)).child(menu).into_any_element())
    }

    /// Reads the marketplaces' plugins off the UI thread.
    pub(in crate::shell) fn plugins_load(&mut self, cx: &mut Context<Self>) {
        let dir = plugins::plugins_dir(&home());
        cx.spawn(async move |this, cx| {
            let all = cx.background_spawn(async move { plugins::read_catalog(&dir) }).await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.plugins = Some(all);
                cx.notify();
            });
        })
        .detach();
    }

    /// Install a plugin (Add server's menu): the Plugins view.
    pub(in crate::shell) fn plugins_open(&mut self, cx: &mut Context<Self>) {
        self.mcp.add_menu = false;
        self.mcp.plugins_view = true;
        self.mcp.pane = Pane::List;
        self.plugins_load(cx);
        cx.notify();
    }

    fn plugins_install(&mut self, plugin: Plugin, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let shown = mcp::pretty(&plugin.name);
        self.mcp.changing = Some(plugin.id());
        self.mcp.error = None;
        self.mcp.notice = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let out = mcp::run(Agent::Claude, &plugins::install_args(&plugin), &home(), INSTALL_TIMEOUT)?;
            if out.ok() { Ok(()) } else { Err(out.said()) }
        });
        self.plugins_after(job, t!("plugins.done_installed", name = shown).into(), cx);
    }

    /// Turn on a plugin that was turned off: `claude plugin enable`.
    fn plugins_turn_on(&mut self, id: String, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() {
            return;
        }
        let shown = mcp::pretty(id.split('@').next().unwrap_or(&id));
        self.mcp.changing = Some(id.clone());
        self.mcp.error = None;
        self.mcp.notice = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let out = mcp::run(Agent::Claude, &mcp::plugin_switch_args(&id, true), &home(), mcp::CHANGE_TIMEOUT)?;
            if out.ok() { Ok(()) } else { Err(out.said()) }
        });
        self.plugins_after(job, t!("plugins.done_on", name = shown).into(), cx);
    }

    pub(in crate::shell) fn plugins_add_market(&mut self, cx: &mut Context<Self>) {
        let source = self.mcp.market_input.read(cx).text().trim().to_string();
        if source.is_empty() || self.mcp.changing.is_some() {
            return;
        }
        self.mcp.changing = Some(source.clone());
        self.mcp.error = None;
        self.mcp.notice = None;
        cx.notify();
        let job = cx.background_spawn({
            let source = source.clone();
            async move {
                let out = mcp::run(Agent::Claude, &plugins::add_marketplace_args(&source), &home(), INSTALL_TIMEOUT)?;
                if out.ok() { Ok(()) } else { Err(out.said()) }
            }
        });
        self.plugins_after(job, t!("plugins.done_market", source = source).into(), cx);
    }

    /// After a change: what it said, the plugins and servers read again.
    fn plugins_after(&mut self, job: gpui::Task<Result<(), String>>, done: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.changing = None;
                match result {
                    Ok(()) => {
                        this.mcp.notice = Some(done);
                        this.mcp.adding_market = false;
                        this.mcp.market_input.update(cx, |input, cx| input.prefill("", cx));
                    },
                    Err(error) => this.mcp.error = Some(error),
                }
                this.plugins_load(cx);
                this.mcp_reload_all(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Plugins view.
    pub(in crate::shell) fn plugins_pane(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let query = self.mcp.plugin_search.read(cx).text().trim().to_lowercase();
        let all = self.mcp.plugins.as_deref().unwrap_or_default();
        let shown: Vec<&Plugin> = all
            .iter()
            .filter(|plugin| match self.mcp.plugin_filter {
                // Codex and Gemini take a plugin's MCP servers and skills, nothing else.
                2 | 3 => plugin.parts.every_agent(),
                _ => true,
            })
            .filter(|plugin| query.is_empty() || plugin.name.to_lowercase().contains(&query) || plugin.description.to_lowercase().contains(&query) || plugin.marketplace.to_lowercase().contains(&query))
            .collect();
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
                    .child(div().flex_1().flex().child(self.mcp_title_switch(t!("plugins.title").into(), theme, cx)))
                    .child(probed(
                        "plugins-add-market",
                        pill_button("plugins-add-market", t!("plugins.add_market").into(), self.mcp.adding_market, Some(PLUS), theme).on_click(cx.listener(|this, _, window, cx| {
                            this.mcp.adding_market = !this.mcp.adding_market;
                            this.mcp.error = None;
                            if this.mcp.adding_market {
                                window.focus(&gpui::Focusable::focus_handle(this.mcp.market_input.read(cx), cx), cx);
                            }
                            cx.notify();
                        })),
                    )),
            )
            .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("plugins.subline").to_string()));
        let busy = self.mcp.changing.is_some();
        let market_form = self.mcp.adding_market.then(|| {
            div()
                .flex_none()
                .px_4()
                .pb(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(probed("plugins-market-input", self.mcp.market_input.clone()))
                .child(div().text_size(px(12.0)).line_height(px(17.0)).text_color(theme.muted_foreground).child(t!("plugins.market_help").to_string()))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(probed(
                            "plugins-market-cancel",
                            pill_button("plugins-market-cancel", t!("mcp.cancel").into(), false, None, theme).on_click(cx.listener(|this, _, _, cx| {
                                this.mcp.adding_market = false;
                                cx.notify();
                            })),
                        ))
                        .child(probed(
                            "plugins-market-go",
                            pill_button("plugins-market-go", if busy { t!("mcp.adding").into() } else { t!("mcp.add").into() }, !busy, None, theme)
                                .on_click(cx.listener(|this, _, _, cx| this.plugins_add_market(cx))),
                        )),
                )
        });
        let search_text = self.mcp.plugin_search.read(cx).text().to_string();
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
            .child(div().flex_1().min_w_0().child(probed("plugins-search", self.mcp.plugin_search.clone())))
            .when(!search_text.is_empty(), |this| {
                this.child(probed(
                    "plugins-search-clear",
                    div().id("plugins-search-clear").cursor_pointer().child(icon(X).size(px(13.0)).text_color(theme.muted_foreground)).on_click(cx.listener(|this, _, _, cx| {
                        this.mcp.plugin_search.update(cx, |input, cx| input.prefill("", cx));
                        cx.notify();
                    })),
                ))
            });
        let chip = |id: &'static str, label: String, which: usize, cx: &mut Context<Self>| {
            let on = self.mcp.plugin_filter == which;
            probed(
                id,
                div()
                    .id(id)
                    .h(px(28.0))
                    .px(px(11.0))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(on, |this| this.bg(brand::panel_raised()).text_color(theme.foreground))
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp.plugin_filter = which;
                        cx.notify();
                    })),
            )
        };
        let chips = div()
            .flex_none()
            .px_4()
            .pt(px(10.0))
            .pb(px(10.0))
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .child(chip("plugins-filter-all", t!("plugins.all").into(), 0, cx))
            .child(chip("plugins-filter-claude", "Claude Code".into(), 1, cx))
            .child(chip("plugins-filter-codex", "Codex".into(), 2, cx))
            .child(chip("plugins-filter-gemini", "Gemini".into(), 3, cx));
        let mut rows: Vec<AnyElement> = shown.iter().enumerate().map(|(ix, plugin)| self.plugin_card(ix, plugin, theme, cx)).collect();
        let quiet = |text: String| div().px_4().py_3().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text).into_any_element();
        if self.mcp.plugins.is_none() {
            rows.push(quiet(t!("plugins.loading").into()));
        } else if all.is_empty() {
            rows.push(quiet(t!("plugins.none").into()));
        } else if shown.is_empty() {
            rows.push(quiet(t!("plugins.none_found").into()));
        }
        if let Some(error) = &self.mcp.error {
            rows.push(div().px_4().py_2().text_size(px(12.0)).text_color(brand::apricot()).child(error.clone()).into_any_element());
        }
        if let Some(notice) = &self.mcp.notice {
            rows.push(quiet(notice.clone()));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .children(market_form)
            .child(search)
            .child(chips)
            .child(div().flex_none().h(px(1.0)).bg(theme.border))
            .child(ScrollArea::new("plugins-scroll").flex_1().min_h_0().child(div().flex().flex_col().children(rows)))
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(theme.muted_foreground)
                    .child(t!("plugins.foot").to_string()),
            )
            .into_any_element()
    }

    /// A plugin: its mark, name and line, Install or Installed, then what it holds.
    fn plugin_card(&self, ix: usize, plugin: &Plugin, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let green: Hsla = brand::success();
        let orange = brand::fox_orange();
        let tag = |text: String, color: Option<Hsla>| {
            div()
                .h(px(22.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(color.map_or(theme.border, |color| color.opacity(0.5)))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color.unwrap_or(theme.muted_foreground))
                .child(text)
                .into_any_element()
        };
        let parts = &plugin.parts;
        let mut tags = vec![if parts.every_agent() { tag(t!("plugins.all_agents").into(), Some(green)) } else { tag(t!("plugins.claude_only").into(), Some(orange)) }];
        for (count, key) in [(parts.servers, "plugins.servers"), (parts.skills, "plugins.skills"), (parts.commands, "plugins.commands"), (parts.subagents, "plugins.subagents")] {
            if count > 0 {
                tags.push(tag(crate::i18n::count(count, key), None));
            }
        }
        for event in &parts.hooks {
            tags.push(tag(t!("plugins.hook", when = hook_words(event)).into(), Some(orange)));
        }
        let installing = self.mcp.changing.as_deref() == Some(plugin.id().as_str());
        let action: AnyElement = if plugin.installed && !plugin.enabled && !installing {
            let id = plugin.id();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().text_size(px(12.5)).text_color(theme.muted_foreground).child(t!("plugins.off").to_string()))
                .child(probed(
                    format!("plugins-turn-on-{ix}"),
                    pill_button(("plugins-turn-on", ix), t!("plugins.turn_on").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.plugins_turn_on(id.clone(), cx))),
                ))
                .into_any_element()
        } else if plugin.installed && !installing {
            div().flex().items_center().gap(px(5.0)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(green).child(icon(CHECK).size(px(13.0)).text_color(green)).child(t!("plugins.installed").to_string()).into_any_element()
        } else if installing {
            crate::shell::glyph_mark(crate::shell::atoms::glyphs::Glyph::Working, 14.0, format!("plugins-installing-{ix}"), theme, cx).into_any_element()
        } else {
            let install = plugin.clone();
            probed(
                format!("plugins-install-{ix}"),
                pill_button(("plugins-install", ix), t!("plugins.install").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| this.plugins_install(install.clone(), cx))),
            )
        };
        let connector = loomfox_core::worker::Connector { id: plugin.name.clone(), name: mcp::pretty(&plugin.name), ..Default::default() };
        let description = if plugin.description.is_empty() { plugin.marketplace.clone() } else { plugin.description.clone() };
        div()
            .px_4()
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                probed(
                    format!("plugins-card-{ix}"),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(crate::shell::atoms::logos::connector_logo(&connector, 26.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(plugin.name.clone()))
                                .child(div().truncate().text_size(px(12.0)).text_color(theme.muted_foreground).child(description)),
                        )
                        .child(action),
                ),
            )
            .child(div().pl(px(36.0)).flex().flex_wrap().gap(px(6.0)).children(tags))
            .into_any_element()
    }
}
