//! The MCP servers tab's other view, Plugins: the title switches between them ("MCP servers ⌄"
//! opens a menu with both). Every plugin of the marketplaces Claude Code knows
//! ([`loomfox_agents::plugins`]), what each holds, which agents take it, and Install
//! (`claude plugin install`, asked first); Add marketplace (`claude plugin marketplace add`).
//! Only Claude Code has plugins: a plugin whose files hold MCP servers and skills alone suits
//! every agent, and its servers can be added to Codex; the rest is Claude Code's. Brand logos and
//! names only for Anthropic's own marketplace ([`plugins::OFFICIAL`]): any other shows its raw
//! name, its marketplace and where it comes from.

use gpui::{AnyElement, Context, FontWeight, Hsla, MouseDownEvent, div, prelude::*, px, rgb};
use loomfox_agents::mcp::{self, Agent, Server};
use loomfox_agents::plugins::{self, Plugin};

use crate::shell::Shell;
use crate::shell::organisms::mcp_panel::{McpSession, Pane, home, pill_button};
use crate::shell::pages::onboarding::{probed, probed_shrink};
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

    /// Reads the marketplaces' plugins off the UI thread, and the selected company's own
    /// marketplaces.
    pub(in crate::shell) fn plugins_load(&mut self, cx: &mut Context<Self>) {
        let dir = plugins::plugins_dir(&home());
        let company = self.current_company().map(|company| company.path.clone());
        cx.spawn(async move |this, cx| {
            let (all, markets) = cx.background_spawn(async move { (plugins::read_catalog(&dir), company.map(|company| plugins::company_markets(&company)).unwrap_or_default()) }).await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.plugins = Some(all);
                this.mcp.company_markets = markets;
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
        self.mcp.plugin_confirm = None;
        let shown = shown_name(&plugin);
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
        let shown = id.split('@').next().unwrap_or(&id).to_string();
        self.mcp.changing = Some(id.clone());
        self.mcp.error = None;
        self.mcp.notice = None;
        cx.notify();
        let job = cx.background_spawn(async move {
            let args = mcp::plugin_switch_args(&id, true).ok_or_else(|| t!("mcp.no_such_plugin", name = id).to_string())?;
            let out = mcp::run(Agent::Claude, &args, &home(), mcp::CHANGE_TIMEOUT)?;
            if out.ok() { Ok(()) } else { Err(out.said()) }
        });
        self.plugins_after(job, t!("plugins.done_on", name = shown).into(), cx);
    }

    /// Adds a marketplace; with a company selected, it becomes that company's (kept in its
    /// folder, [`plugins::note_company_market`]).
    pub(in crate::shell) fn plugins_add_market(&mut self, cx: &mut Context<Self>) {
        let source = self.mcp.market_input.read(cx).text().trim().to_string();
        if source.is_empty() || self.mcp.changing.is_some() {
            return;
        }
        let Some(args) = plugins::add_marketplace_args(&source) else {
            self.mcp.error = Some(t!("plugins.market_flag").into());
            cx.notify();
            return;
        };
        self.mcp.changing = Some(source.clone());
        self.mcp.error = None;
        self.mcp.notice = None;
        cx.notify();
        let company = self.current_company().map(|company| company.path.clone());
        let job = cx.background_spawn({
            let source = source.clone();
            async move {
                let dir = plugins::plugins_dir(&home());
                let before = plugins::read_marketplaces(&dir);
                let out = mcp::run(Agent::Claude, &args, &home(), INSTALL_TIMEOUT)?;
                if !out.ok() {
                    return Err(out.said());
                }
                if let Some(company) = company
                    && let Some(name) = plugins::added_market(&before, &plugins::read_marketplaces(&dir), &source)
                    && let Err(error) = plugins::note_company_market(&company, &name)
                {
                    eprintln!("loomfox: could not keep the company's marketplace: {error}");
                }
                Ok(())
            }
        });
        self.plugins_after(job, t!("plugins.done_market", source = source).into(), cx);
    }

    /// Add its servers to Codex, first step: what it would add, named after the plugin, or the
    /// names Codex already has. Nothing is written until you confirm it.
    fn plugins_codex_ask(&mut self, plugin: &Plugin, cx: &mut Context<Self>) {
        let Some(root) = plugin.root.as_deref() else { return };
        self.mcp.codex_confirm = Some((plugin.id(), mcp::plugin_codex_servers(&home(), &plugin.name, root)));
        cx.notify();
    }

    /// Adds the plugin's servers to Codex as you confirmed them (`shown`): only if they are still
    /// exactly those and none of their names has appeared in Codex meanwhile.
    fn plugins_to_codex(&mut self, plugin: Plugin, shown: Vec<Server>, cx: &mut Context<Self>) {
        if self.mcp.changing.is_some() || !plugin.parts.every_agent() {
            return;
        }
        let Some(root) = plugin.root.clone() else { return };
        self.mcp.codex_confirm = None;
        self.mcp.changing = Some(plugin.id());
        self.mcp.error = None;
        self.mcp.notice = None;
        self.mcp.results.clear();
        cx.notify();
        let job = cx.background_spawn(async move {
            let home = home();
            match mcp::plugin_codex_servers(&home, &plugin.name, &root) {
                Ok(servers) if servers == shown => {
                    let plan: mcp::Plan = servers.iter().map(|server| (mcp::Target::Codex, Ok(mcp::copy_change(server, mcp::Target::Codex, &home)))).collect();
                    Ok(mcp::run_plan(&plan, &mcp::find))
                },
                Ok(_) => Err(t!("plugins.codex_changed").to_string()),
                Err(taken) => Err(t!("plugins.codex_taken", names = taken.join(", ")).to_string()),
            }
        });
        cx.spawn(async move |this, cx| {
            let results = job.await;
            let _ = this.update(cx, |this, cx| {
                this.mcp.changing = None;
                match results {
                    Ok(results) => this.mcp.results = results,
                    Err(error) => this.mcp.error = Some(error),
                }
                this.mcp_reload_all(cx);
                cx.notify();
            });
        })
        .detach();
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
                4 => self.mcp.company_markets.contains(&plugin.marketplace),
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
            .child(chip("plugins-filter-gemini", "Gemini".into(), 3, cx))
            // The selected company's own marketplaces, by the company's name.
            .when_some(self.current_company().filter(|_| !self.mcp.company_markets.is_empty() || self.mcp.plugin_filter == 4).map(|company| company.name.clone()), |this, name| this.child(chip("plugins-filter-company", name, 4, cx)));
        let mut rows: Vec<AnyElement> = shown.iter().enumerate().map(|(ix, plugin)| self.plugin_card(ix, plugin, theme, cx)).collect();
        let quiet = |text: String| div().px_4().py_3().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text).into_any_element();
        if self.mcp.plugins.is_none() {
            rows.push(quiet(t!("plugins.loading").into()));
        } else if all.is_empty() {
            rows.push(quiet(t!("plugins.none").into()));
        } else if shown.is_empty() {
            rows.push(quiet(t!("plugins.none_found").into()));
        }
        // What the last change did goes first.
        let mut first: Vec<AnyElement> = Vec::new();
        if let Some(error) = &self.mcp.error {
            first.push(div().px_4().py_2().text_size(px(12.0)).text_color(brand::apricot()).child(error.clone()).into_any_element());
        }
        if let Some(notice) = &self.mcp.notice {
            first.push(quiet(notice.clone()));
        }
        first.extend(self.mcp_results(theme));
        rows.splice(0..0, first);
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
        let mut tags = Vec::new();
        if !parts.known {
            // Fetched from elsewhere on install: what its entry claims isn't shown as fact.
            tags.push(tag(t!("plugins.unknown").into(), Some(orange)));
        } else {
            tags.push(if parts.every_agent() { tag(t!("plugins.all_agents").into(), Some(green)) } else { tag(t!("plugins.claude_only").into(), Some(orange)) });
            for (count, key) in [(parts.servers, "plugins.servers"), (parts.skills, "plugins.skills"), (parts.commands, "plugins.commands"), (parts.subagents, "plugins.subagents")] {
                if count > 0 {
                    tags.push(tag(crate::i18n::count(count, key), None));
                }
            }
            for event in &parts.hooks {
                tags.push(tag(t!("plugins.hook", when = hook_words(event)).into(), Some(orange)));
            }
            if parts.unread_hooks {
                tags.push(tag(t!("plugins.runs_hooks").into(), Some(orange)));
            }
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
            // Install asks first ([`Self::plugin_confirm`]).
            let id = plugin.id();
            probed(
                format!("plugins-install-{ix}"),
                pill_button(("plugins-install", ix), t!("plugins.install").into(), false, None, theme).on_click(cx.listener(move |this, _, _, cx| {
                    this.mcp.plugin_confirm = Some(id.clone());
                    cx.notify();
                })),
            )
        };
        // A brand's mark and name only for Anthropic's own marketplace.
        let mark = if plugin.official {
            crate::shell::atoms::logos::connector_logo(&loomfox_core::worker::Connector { id: plugin.name.clone(), name: shown_name(plugin), ..Default::default() }, 26.0)
        } else {
            crate::shell::atoms::logos::letter_mark(&plugin.id(), &plugin.name, 26.0)
        };
        let description = if plugin.description.is_empty() { None } else { Some(plugin.description.clone()) };
        let origin = if plugin.market_source.is_empty() { plugin.marketplace.clone() } else { format!("{} · {}", plugin.marketplace, plugin.market_source) };
        let to_codex = (self.mcp.installed.contains(&mcp::Target::Codex) && plugin.installed && parts.every_agent() && parts.servers > 0 && plugin.root.is_some() && !installing).then(|| {
            let copy = plugin.clone();
            probed(
                format!("plugins-to-codex-{ix}"),
                pill_button(("plugins-to-codex", ix), t!("plugins.to_codex").into(), false, Some(PLUS), theme).on_click(cx.listener(move |this, _, _, cx| this.plugins_codex_ask(&copy, cx))),
            )
        });
        let confirm = (self.mcp.plugin_confirm.as_deref() == Some(plugin.id().as_str())).then(|| self.plugin_confirm(ix, plugin, theme, cx));
        let codex_confirm = self.mcp.codex_confirm.as_ref().filter(|(id, _)| *id == plugin.id()).map(|(_, servers)| self.codex_confirm(ix, plugin, servers, theme, cx));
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
                        .child(mark)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(shown_name(plugin)))
                                .children(description.map(|description| div().truncate().text_size(px(12.0)).text_color(theme.muted_foreground).child(description)))
                                .child(probed(format!("plugins-origin-{ix}"), div().flex_1().min_w_0().text_size(px(12.0)).line_height(px(17.0)).text_color(theme.muted_foreground).child(origin))),
                        )
                        .child(action),
                ),
            )
            .child(div().pl(px(36.0)).flex().flex_wrap().gap(px(6.0)).children(tags))
            .children(to_codex.map(|button| div().pl(px(36.0)).flex().child(button)))
            .children(confirm)
            .children(codex_confirm)
            .into_any_element()
    }

    /// Before Add its servers to Codex: each server's name (after the plugin) and its command or
    /// address; or, when Codex already has one of those names, why nothing will be added.
    fn codex_confirm(&self, ix: usize, plugin: &Plugin, servers: &Result<Vec<Server>, Vec<String>>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let line = |text: String| div().flex_1().min_w_0().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(text);
        let mut body: Vec<AnyElement> = Vec::new();
        match servers {
            Ok(servers) => {
                for (n, server) in servers.iter().enumerate() {
                    body.push(probed_shrink(format!("plugins-codex-server-{n}"), div().flex_1().min_w_0().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.foreground).child(format!("{} · {}", server.name, server.transport.target()))).into_any_element());
                }
            },
            Err(taken) => body.push(probed("plugins-codex-taken", line(t!("plugins.codex_taken", names = taken.join(", ")).to_string()).text_color(brand::apricot())).into_any_element()),
        }
        let go = servers.as_ref().ok().map(|servers| {
            let (plugin, servers) = (plugin.clone(), servers.clone());
            probed(
                "plugins-codex-go",
                pill_button("plugins-codex-go", t!("plugins.codex_go").into(), true, None, theme).on_click(cx.listener(move |this, _, _, cx| this.plugins_to_codex(plugin.clone(), servers.clone(), cx))),
            )
        });
        probed(
            format!("plugins-codex-confirm-{ix}"),
            div()
                .ml(px(36.0))
                .flex_1()
                .min_w_0()
                .p(px(12.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border)
                .bg(rgb(0x121214))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(t!("plugins.codex_title").to_string()))
                .children(body)
                .child(
                    div()
                        .pt(px(4.0))
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(probed(
                            "plugins-codex-cancel",
                            pill_button("plugins-codex-cancel", t!("mcp.cancel").into(), false, None, theme).on_click(cx.listener(|this, _, _, cx| {
                                this.mcp.codex_confirm = None;
                                cx.notify();
                            })),
                        ))
                        .children(go),
                ),
        )
    }

    /// Before Install: the plugin's full id, where it comes from, and whether it can run hooks
    /// or its contents are unknown; Install only from here.
    fn plugin_confirm(&self, ix: usize, plugin: &Plugin, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // Its own source and its marketplace's, apart: one never stands in for the other.
        let source = plugin.origin();
        let market = if plugin.market_source.is_empty() { t!("plugins.confirm_market", market = plugin.marketplace).to_string() } else { t!("plugins.confirm_market", market = format!("{} · {}", plugin.marketplace, plugin.market_source)).to_string() };
        let warning = plugin.caution().map(|caution| match caution {
            plugins::Caution::Unknown => t!("plugins.confirm_unknown"),
            plugins::Caution::Hooks => t!("plugins.confirm_hooks"),
        });
        let install = plugin.clone();
        probed(
            format!("plugins-confirm-{ix}"),
            div()
                .ml(px(36.0))
                .flex_1()
                .min_w_0()
                .p(px(12.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border)
                .bg(rgb(0x121214))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::BOLD).text_color(theme.foreground).child(t!("plugins.confirm_title", id = plugin.id()).to_string()))
                .child(probed("plugins-confirm-source", div().flex_1().min_w_0().text_size(px(12.5)).line_height(px(18.0)).text_color(if source.is_some() { theme.muted_foreground } else { brand::fox_orange() }).child(source.map_or_else(|| t!("plugins.unknown_source").to_string(), |source| t!("plugins.confirm_source", source = source).to_string()))))
                .child(probed("plugins-confirm-market", div().flex_1().min_w_0().text_size(px(12.5)).line_height(px(18.0)).text_color(theme.muted_foreground).child(market)))
                .children(warning.map(|warning| div().text_size(px(12.5)).line_height(px(18.0)).text_color(brand::fox_orange()).child(warning.to_string())))
                .child(
                    div()
                        .pt(px(4.0))
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(probed(
                            "plugins-confirm-cancel",
                            pill_button("plugins-confirm-cancel", t!("mcp.cancel").into(), false, None, theme).on_click(cx.listener(|this, _, _, cx| {
                                this.mcp.plugin_confirm = None;
                                cx.notify();
                            })),
                        ))
                        .child(probed(
                            "plugins-confirm-go",
                            pill_button("plugins-confirm-go", t!("plugins.install").into(), true, None, theme).on_click(cx.listener(move |this, _, _, cx| this.plugins_install(install.clone(), cx))),
                        )),
                ),
        )
    }
}

/// A plugin's name as shown: a brand's proper name only for Anthropic's marketplace, else as
/// written.
fn shown_name(plugin: &Plugin) -> String {
    if !plugin.official {
        return plugin.name.clone();
    }
    mcp::service_name(&plugin.name).map_or_else(|| mcp::pretty(&plugin.name), str::to_string)
}
