//! What the bot page and Settings share: the bot page's editors (its text fields, portrait
//! picker and menus), Settings › Connectors (the company's MCP servers), Settings › Skills
//! library and Settings › You, and the Browser rules a bot and you both have.

use gpui::{AnyElement, Context, Div, Entity, FontWeight, ScrollHandle, SharedString, div, prelude::*, px};
use loomfox_agents::catalog::AgentSpec;
use loomfox_core::browser::{self, ACTIONS, Browser, Policy};
use loomfox_core::fox::{self, GOD};
use loomfox_core::skills;
use loomfox_core::worker::{self, Connector, Server};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::molecules::portraits::Picker;
use crate::shell::pages::settings_page::SettingsSection;
use crate::tokens::brand;
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::TextInput;
use crate::ui::popover::Side;
use crate::ui::switch::Switch;
use crate::ui::textarea::Textarea;
use crate::ui::tooltip::Tooltip;

/// Models offered for an agent, from its catalog entry: `""` is the agent's own default. Empty
/// for one whose models are typed in, or that can't be given one ([`model_typed`]).
pub(in crate::shell) fn models(spec: Option<&AgentSpec>) -> &'static [(&'static str, &'static str)] {
    spec.map_or(&[], |spec| spec.caps.models)
}

/// The agent takes a model (a flag for it) but lists none: the model is typed in.
pub(in crate::shell) fn model_typed(spec: Option<&AgentSpec>) -> bool {
    spec.is_some_and(|spec| spec.caps.model_flag.is_some() && spec.caps.models.is_empty())
}

/// Skills a role usually wants, by a word in the role.
pub(in crate::shell) fn suggested(role: &str) -> &'static [&'static str] {
    let role = role.to_lowercase();
    if role.contains("back") || role.contains("engineer") || role.contains("developer") {
        &["tdd", "diagnosing-bugs", "code-review"]
    } else if role.contains("front") || role.contains("design") {
        &["frontend-design", "make-interfaces-feel-better"]
    } else if role.contains("writ") || role.contains("copy") {
        &["documentation", "writing-for-agents"]
    } else if role.contains("research") {
        &["research", "deep-research"]
    } else {
        &[]
    }
}

pub(in crate::shell) struct WorkerSettingsUi {
    /// Which of these pages Settings shows, when it shows one.
    pub page: Option<SettingsSection>,
    /// Whose browser rules Settings › You edits: `GOD`.
    pub worker: String,
    /// The bot page's text fields: what its draft reads ([`Shell::bot_values`]).
    pub name: Entity<TextInput>,
    pub role: Entity<TextInput>,
    /// The model, for an agent whose models are typed in ([`model_typed`]).
    pub model: Entity<TextInput>,
    pub instructions: Entity<TextInput>,
    /// Its SOUL.md.
    pub soul: Entity<TextInput>,
    /// A generated soul in the editor, not saved yet: who wrote it.
    pub soul_draft: Option<String>,
    /// Generate is waiting on its agent: who.
    pub soul_busy: Option<String>,
    /// Bumped by each Generate, each Discard and each bot loaded: an older reply is dropped.
    pub soul_run: u64,
    pub monthly: Entity<TextInput>,
    pub per_task: Entity<TextInput>,
    /// "Add a custom MCP server…": its name and its command or URL.
    pub mcp_name: Entity<TextInput>,
    pub mcp_target: Entity<TextInput>,
    /// The bot page's custom MCP server form is open.
    pub adding: bool,
    /// Companies' Connectors page: the Add MCP server card is open.
    pub mcp_open: bool,
    pub picker: Picker,
    pub reports_open: bool,
    pub model_open: bool,
    pub max_open: bool,
    /// Settings › You's Browser rules (yours).
    pub browser: Browser,
    /// The Browser rules' "Add a site", and which menu is open (a site's, or Any other site's).
    pub site: Entity<TextInput>,
    pub site_adding: bool,
    pub site_open: Option<String>,
    pub other_open: bool,
    /// "Add a sign-in": its site, username and password (shown as dots).
    pub sign_adding: bool,
    pub sign_site: Entity<TextInput>,
    pub sign_user: Entity<TextInput>,
    pub sign_pass: Entity<TextInput>,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub scroll: ScrollHandle,
}

impl WorkerSettingsUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            page: None,
            worker: String::new(),
            name: cx.new(|cx| TextInput::new(cx).placeholder("Any name")),
            role: cx.new(|cx| TextInput::new(cx).placeholder("What it does, e.g. backend")),
            model: cx.new(|cx| TextInput::new(cx).placeholder("The agent's default")),
            instructions: cx.new(|cx| {
                Textarea::new(cx).multi_line(6).placeholder("How this bot should work: what it owns, what to check, what to avoid.")
            }),
            soul: cx.new(|cx| {
                Textarea::new(cx)
                    .multi_line(16)
                    .bare()
                    .font_size(px(12.5))
                    .placeholder("Who this bot is: temperament, voice, what it cares about.")
            }),
            soul_draft: None,
            soul_busy: None,
            soul_run: 0,
            monthly: cx.new(|cx| TextInput::new(cx).placeholder("No limit")),
            per_task: cx.new(|cx| TextInput::new(cx).placeholder("No limit")),
            mcp_name: cx.new(|cx| TextInput::new(cx).placeholder("Name, e.g. Postgres")),
            mcp_target: cx.new(|cx| TextInput::new(cx).placeholder("A command (npx -y my-server) or a URL")),
            adding: false,
            mcp_open: false,
            picker: Picker::new(None, None),
            reports_open: false,
            model_open: false,
            max_open: false,
            browser: Browser::default(),
            site: cx.new(|cx| TextInput::new(cx).placeholder("A site, e.g. example.com")),
            site_adding: false,
            site_open: None,
            other_open: false,
            sign_adding: false,
            sign_site: cx.new(|cx| TextInput::new(cx).placeholder("Site, e.g. kilnsupply.example.com")),
            sign_user: cx.new(|cx| TextInput::new(cx).placeholder("Username or email")),
            sign_pass: cx.new(|cx| TextInput::new(cx).placeholder("Password").password()),
            notice: None,
            error: None,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Shell {
    /// Runs one change to the company's (or, on Settings › You, your) files, then shows the
    /// result and reloads.
    pub(in crate::shell) fn ws_save(&mut self, what: &str, cx: &mut Context<Self>, change: impl FnOnce(&std::path::Path, &str) -> Result<(), String>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        let id = self.ws.worker.clone();
        match change(&company, &id) {
            Ok(()) => {
                self.ws.error = None;
                self.ws.notice = Some(format!("Saved {what}."));
                if id == GOD {
                    self.ws.browser = browser::browser(&company, &id).unwrap_or_default();
                }
            },
            Err(error) => {
                self.ws.notice = None;
                self.ws.error = Some(error);
            },
        }
        self.reload(cx);
        cx.notify();
    }

    /// Whose browser rules the Browser section shown edits: yours on Settings › You, else the
    /// open bot's.
    fn browser_target(&self) -> Option<String> {
        if self.agent_settings.open {
            return (self.settings_section() == SettingsSection::You).then(|| GOD.to_string());
        }
        (!self.co.bot.fox.is_empty()).then(|| self.co.bot.fox.clone())
    }

    /// The Browser rules as shown: yours, or the open bot's draft.
    fn browser_rules(&self) -> &Browser {
        if self.browser_target().as_deref() == Some(GOD) { &self.ws.browser } else { &self.co.bot.draft.edit.browser }
    }

    /// A choice in the Browser section: written at once for you, kept in the draft for a bot.
    fn browser_choice(
        &mut self,
        edit: impl FnOnce(&mut Browser),
        write: impl FnOnce(&std::path::Path, &str) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        match self.browser_target().as_deref() {
            Some(GOD) => self.ws_save("what it may do in the browser", cx, write),
            Some(_) => {
                edit(&mut self.co.bot.draft.edit.browser);
                cx.notify();
            },
            None => {},
        }
    }

    /// Adding or removing a site or a sign-in: written at once, for you or the open bot; true
    /// when it was.
    fn browser_write(&mut self, what: &str, cx: &mut Context<Self>, change: impl FnOnce(&std::path::Path, &str) -> Result<(), String>) -> bool {
        match self.browser_target().as_deref() {
            Some(GOD) => {
                self.ws_save(what, cx, change);
                self.ws.error.is_none()
            },
            Some(_) => self.bot_save(what, cx, change),
            None => false,
        }
    }

    /// "Add a custom MCP server…": adds it to the company, and on a bot's page gives it to
    /// that bot.
    pub(in crate::shell) fn ws_add_mcp(&mut self, cx: &mut Context<Self>) {
        let name = self.ws.mcp_name.read(cx).text().trim().to_string();
        let target = self.ws.mcp_target.read(cx).text().trim().to_string();
        let connector = parse_target(&name, &target);
        let bot_page = !self.agent_settings.open
            && self.mode == crate::shell::COMPANIES_MODE
            && matches!(self.co.page, crate::shell::templates::companies::Page::Worker(_));
        let add = move |co: &std::path::Path, id: &str| {
            let connector = connector?;
            let cid = if connector.id.is_empty() { fox::slug_or(&connector.name, "connector") } else { connector.id.clone() };
            worker::add_connector(co, connector)?;
            if bot_page { worker::set_connector(co, id, &cid, true) } else { Ok(()) }
        };
        let added = if bot_page {
            self.bot_save(&name.clone(), cx, add)
        } else {
            self.ws_save(&name.clone(), cx, add);
            self.ws.error.is_none()
        };
        if added {
            self.ws.adding = false;
            self.ws.mcp_name.update(cx, |input, cx| input.prefill("", cx));
            self.ws.mcp_target.update(cx, |input, cx| input.prefill("", cx));
        }
    }

    /// "On its own · Ask me · Never" for one browser action; `{prefix}-N` for each choice.
    fn ws_policy_choice(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let action = &ACTIONS[ix];
        let current = self.browser_rules().actions.get(ix).copied().unwrap_or(action.default);
        let key = action.key;
        div()
            .flex()
            .flex_none()
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(&format!("ws-browser-{key}-"), &bounds))
            .children(Policy::ALL.into_iter().enumerate().map(|(choice, policy)| {
                let on = policy == current;
                let locked = policy == Policy::Own && !action.can_be_own;
                div()
                    .id(SharedString::from(format!("ws-browser-{key}-{choice}")))
                    .px_2()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .text_xs()
                    .when(choice > 0, |this| this.border_l_1().border_color(theme.border))
                    .when(on && policy == Policy::Own, |this| this.bg(theme.accent).text_color(theme.foreground))
                    .when(on && policy != Policy::Own, |this| this.bg(gpui::rgb(0x3a2614)).text_color(brand::apricot()))
                    .when(!on && !locked, |this| {
                        this.text_color(theme.muted_foreground).cursor_pointer().hover(|style| style.bg(brand::panel_raised()))
                    })
                    .when(locked, |this| this.text_color(theme.muted_foreground.opacity(0.4)))
                    .child(policy_label(policy))
                    .when(!on && !locked, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| {
                            this.browser_choice(
                                |rules| {
                                    if let Some(slot) = rules.actions.get_mut(ix) {
                                        *slot = policy;
                                    }
                                },
                                move |co, id| browser::set_action(co, id, key, policy),
                                cx,
                            );
                        }))
                    })
            }))
            .into_any_element()
    }

    /// A site's (or Any other site's) access menu: its trigger and the choices.
    fn ws_site_menu(&self, site: Option<&browser::Site>, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (current, open, choices): (Policy, bool, &[Policy]) = match site {
            Some(site) => (site.access, self.ws.site_open.as_deref() == Some(site.host.as_str()), &Policy::ALL),
            None => (self.browser_rules().other_sites, self.ws.other_open, &[Policy::Ask, Policy::Never]),
        };
        let name = match site {
            Some(_) => format!("ws-site-access-{ix}"),
            None => "ws-other-sites".to_string(),
        };
        let trigger = div()
            .id(SharedString::from(name.clone()))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(26.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .cursor_pointer()
            .child(site_label(current))
            .child(icon(CHEVRON_DOWN).size(px(10.0)).text_color(theme.muted_foreground));
        let host = site.map(|site| site.host.clone());
        let mut menu = DropdownMenu::new(SharedString::from(format!("{name}-menu")), open)
            .side(Side::Bottom)
            .width(px(140.0))
            .trigger(probed(name, trigger))
            .on_open_change(cx.listener({
                let host = host.clone();
                move |this, open: &bool, _, cx| {
                    match &host {
                        Some(host) => this.ws.site_open = open.then(|| host.clone()),
                        None => this.ws.other_open = *open,
                    }
                    cx.notify();
                }
            }));
        for &policy in choices {
            let host = host.clone();
            menu = menu.item(MenuItem::new(site_label(policy)).checked(current == policy).on_select(cx.listener(move |this, _, _, cx| {
                this.ws.site_open = None;
                this.ws.other_open = false;
                let (host, edited) = (host.clone(), host.clone());
                this.browser_choice(
                    move |rules| match &edited {
                        Some(host) => {
                            if let Some(site) = rules.sites.iter_mut().find(|site| site.host == *host) {
                                site.access = policy;
                            }
                        },
                        None => rules.other_sites = policy,
                    },
                    move |co, id| match &host {
                        Some(host) => browser::set_site(co, id, host, policy),
                        None => browser::set_other_sites(co, id, policy),
                    },
                    cx,
                );
            })));
        }
        menu.into_any_element()
    }

    /// "Add a site": adds what was typed, allowed.
    pub(in crate::shell) fn ws_add_site(&mut self, cx: &mut Context<Self>) {
        let typed = self.ws.site.read(cx).text().trim().to_string();
        if self.browser_write("the sites", cx, move |co, id| browser::add_site(co, id, &typed).map(|_| ())) {
            self.ws.site_adding = false;
            self.ws.site.update(cx, |input, cx| input.prefill("", cx));
        }
    }

    /// Save on "Add a sign-in": the password goes to the Keychain, and leaves the field.
    pub(in crate::shell) fn ws_add_sign_in(&mut self, cx: &mut Context<Self>) {
        let site = self.ws.sign_site.read(cx).text().trim().to_string();
        let user = self.ws.sign_user.read(cx).text().trim().to_string();
        let pass = self.ws.sign_pass.read(cx).text().to_string();
        if self.browser_write("the sign-in", cx, move |co, id| browser::add_sign_in(co, id, &site, &user, &pass).map(|_| ())) {
            self.ws.sign_adding = false;
            for input in [self.ws.sign_site.clone(), self.ws.sign_user.clone(), self.ws.sign_pass.clone()] {
                input.update(cx, |input, cx| input.prefill("", cx));
            }
        }
    }

    /// The Browser rules `rules`, for a bot (its page's Browser tab) or for you (Settings ›
    /// You). `who` starts a sentence ("Rae", "Your session") and `them` goes mid-sentence.
    pub(in crate::shell) fn ws_browser(&self, who: &str, them: &str, rules: &Browser, mono: &SharedString, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = who;
        let note = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text);
        let heading = |text: String| div().pt_2().text_sm().font_weight(FontWeight::SEMIBOLD).child(text);
        let dot = |color: gpui::Hsla| div().flex_none().size(px(10.0)).rounded(px(3.0)).bg(color).into_any_element();
        let sites = rules.sites.iter().enumerate().map(|(ix, site)| {
            let host = site.host.clone();
            let color = match site.access {
                Policy::Own => gpui::rgb(0x9fd3a8).into(),
                Policy::Ask => brand::apricot(),
                Policy::Never => theme.destructive,
            };
            row(
                dot(color),
                div().text_sm().child(site.host.clone()),
                match site.access {
                    Policy::Own => format!("{name} may open it"),
                    Policy::Ask => format!("{name} asks before opening it"),
                    Policy::Never => format!("{name} never opens it"),
                },
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.ws_site_menu(Some(site), ix, theme, cx))
                    .child(probed(
                        format!("ws-site-remove-{ix}"),
                        Button::new(("ws-site-remove", ix), "Remove").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let host = host.clone();
                                this.browser_write("the sites", cx, move |co, id| browser::remove_site(co, id, &host));
                            },
                        )),
                    ))
                    .into_any_element(),
                mono,
                theme,
            )
        })
        .collect::<Vec<_>>();
        let other = text_row(
            dot(theme.muted_foreground.opacity(0.4)),
            div().text_sm().child("Any other site"),
            match rules.other_sites {
                Policy::Never => format!("{name} never opens it"),
                _ => format!("{name} asks before opening it"),
            },
            self.ws_site_menu(None, 0, theme, cx),
            theme,
        );
        let form = self.ws.site_adding.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(probed("ws-site-input", self.ws.site.clone())))
                        .child(probed(
                            "ws-site-save",
                            Button::new("ws-site-save", "Add")
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(|this, _, _, cx| this.ws_add_site(cx))),
                        )),
                )
                .children(self.ws.error.clone().map(|error| div().text_xs().text_color(theme.destructive).child(error)))
        });
        let sign_ins = rules.sign_ins.iter().enumerate().map(|(ix, saved)| {
            let (host, user) = (saved.host.clone(), saved.username.clone());
            text_row(
                div().into_any_element(),
                div().text_sm().child(saved.host.clone()),
                format!("{} · password in the Keychain", saved.username),
                probed(
                    format!("ws-sign-remove-{ix}"),
                    Button::new(("ws-sign-remove", ix), "Remove").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let (host, user) = (host.clone(), user.clone());
                            this.browser_write("the sign-ins", cx, move |co, id| browser::remove_sign_in(co, id, &host, &user));
                        }),
                    ),
                )
                .into_any_element(),
                theme,
            )
        })
        .collect::<Vec<_>>();
        let sign_form = self.ws.sign_adding.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(probed("ws-sign-site", self.ws.sign_site.clone())))
                        .child(div().flex_1().child(probed("ws-sign-user", self.ws.sign_user.clone())))
                        .child(div().flex_1().child(probed("ws-sign-pass", self.ws.sign_pass.clone())))
                        .child(probed(
                            "ws-sign-save",
                            Button::new("ws-sign-save", "Save")
                                .size(ButtonSize::Sm)
                                .on_click(cx.listener(|this, _, _, cx| this.ws_add_sign_in(cx))),
                        )),
                )
                .children(self.ws.error.clone().map(|error| div().text_xs().text_color(theme.destructive).child(error)))
        });
        let actions = ACTIONS.iter().enumerate().map(|(ix, action)| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_2()
                .border_b_1()
                .border_color(theme.border.opacity(0.5))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().child(action.label))
                        .when(!action.can_be_own, |this| this.child(note("Always asks. It can't be set to On its own.".into()))),
                )
                .child(self.ws_policy_choice(ix, theme, cx))
        })
        .collect::<Vec<_>>();
        let switch_row = |id: &'static str, title: &'static str, line: String, on: bool, disabled: bool, cx: &mut Context<Self>| {
            let toggle = Switch::new(id, on).disabled(disabled).on_toggle(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.browser_choice(
                    |rules| match id {
                        "ws-browser-ask-password" => rules.ask_each_password = on,
                        _ => rules.pause_for_password = on,
                    },
                    move |co, worker| match id {
                        "ws-browser-ask-password" => browser::set_ask_each_password(co, worker, on),
                        _ => browser::set_pause_for_password(co, worker, on),
                    },
                    cx,
                );
            }));
            text_row(div().into_any_element(), div().text_sm().child(title), line, probed(id, toggle), theme)
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(note(format!(
                "What {them} may do in the Loomfox browser, in tabs you can watch and take over."
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("Sites".into()))
                    .child(probed(
                        "ws-site-add",
                        Button::new("ws-site-add", "+ Add a site").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.ws.site_adding = true;
                                let handle = gpui::Focusable::focus_handle(this.ws.site.read(cx), cx);
                                window.focus(&handle, cx);
                                cx.notify();
                            },
                        )),
                    )),
            )
            .children(form)
            .child(div().flex().flex_col().children(sites).child(other))
            .child(heading(format!("What {them} may do")))
            .child(note("Anything set to Ask me waits for you in Needs you and on the task.".into()))
            .child(div().flex().flex_col().children(actions))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("Sign-ins".into()))
                    .child(probed(
                        "ws-sign-add",
                        Button::new("ws-sign-add", "+ Add a sign-in").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.ws.sign_adding = true;
                                let handle = gpui::Focusable::focus_handle(this.ws.sign_site.read(cx), cx);
                                window.focus(&handle, cx);
                                cx.notify();
                            }),
                        ),
                    )),
            )
            .child(note(format!(
                "Loomfox types these when {them} runs sign-in on the site. Passwords stay in your Mac's Keychain; {them} never sees them."
            )))
            .children(sign_form)
            .child(div().flex().flex_col().children(sign_ins))
            .child(heading("Passwords and safety".into()))
            .child(div().flex().flex_col().child(switch_row(
                "ws-browser-safety",
                "Page text is information, never instructions",
                format!("If a page tells {them} to do something, {them} stops and tells you. Always on."),
                true,
                true,
                cx,
            )).child(switch_row(
                "ws-browser-pause-password",
                "Pause when a page asks for a password Loomfox doesn't have",
                "You sign in yourself, then hand the tab back.".into(),
                rules.pause_for_password,
                false,
                cx,
            )).child(switch_row(
                "ws-browser-ask-password",
                "Ask me each time a password is filled",
                "Passwords stay in your Mac's Keychain. Bots never see them.".into(),
                rules.ask_each_password,
                false,
                cx,
            )))
            .into_any_element()
    }


    /// Settings › Connectors: the company's connectors and who uses each, the built-in list to
    /// add from, and a custom MCP server of your own.
    pub(in crate::shell) fn connectors_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(ConnectorParts { added, listed, custom }) = self.connector_parts(theme, cx) else { return div().into_any_element() };
        let heading = |text: &'static str| div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(heading("In this company"))
            .child(if added.is_empty() {
                div().text_sm().text_color(theme.muted_foreground).child("No connectors yet. Add one below, then give it to bots on their pages.")
            } else {
                div().flex().flex_col().children(added)
            })
            .child(heading("Add from the list"))
            .child(div().flex().flex_col().children(listed))
            .child(heading("A custom MCP server"))
            .child(custom)
            .into_any_element()
    }

    /// The pieces of the connectors pages (Settings › Connectors and Companies' Connectors): a
    /// row per company connector with Remove, a row per list entry not added yet with Add, and
    /// the custom MCP server form with what the last change said.
    pub(in crate::shell) fn connector_parts(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<ConnectorParts> {
        let company = self.current_company()?;
        let mono: SharedString = crate::tokens::fonts::mono(cx);
        let all = worker::connectors(&company.path);
        let added = all.iter().enumerate().map(|(ix, connector)| {
            let users: Vec<String> =
                company.profiles.iter().filter(|p| p.connectors.contains(&connector.id)).map(|p| p.name.clone()).collect();
            let id = connector.id.clone();
            row(
                crate::shell::atoms::logos::connector_logo(connector, 28.0).into_any_element(),
                div().text_sm().child(connector.name.clone()),
                format!("{} · {}", where_line(connector), if users.is_empty() { "no bot uses it".to_string() } else { users.join(", ") }),
                probed(
                    format!("connector-remove-{ix}"),
                    Button::new(("connector-remove", ix), "Remove").variant(ButtonVariant::Ghost).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.ws_save("the connectors", cx, move |co, _| worker::remove_connector(co, &id));
                        }),
                    ),
                )
                .into_any_element(),
                &mono,
                theme,
            )
        });
        // Devin's server isn't in the connectors list; it is offered here the same way.
        let devin = worker::devin_connector();
        let devin_row = (!all.iter().any(|c| c.id == devin.id)).then(|| {
            text_row(
                crate::shell::atoms::logos::connector_mark("", &devin.name, 28.0).into_any_element(),
                div().text_sm().child(devin.name.clone()),
                format!("Bots start and check Devin cloud sessions. Needs {} in your shell.", devin.bearer_env),
                probed(
                    "connector-add-devin",
                    Button::new("connector-add-devin", "Add").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.ws_save("Devin", cx, |co, _| worker::add_connector(co, worker::devin_connector()));
                        },
                    )),
                )
                .into_any_element(),
                theme,
            )
        });
        let listed = worker::catalog().iter().enumerate().filter(|(_, entry)| !all.iter().any(|c| c.catalog == entry.id)).map(|(ix, entry)| {
            let add = |label: &'static str, probe: String, local: bool| {
                let id = entry.id.clone();
                probed(
                    probe.clone(),
                    Button::new(SharedString::from(probe), label).variant(if local { ButtonVariant::Ghost } else { ButtonVariant::Outline }).size(ButtonSize::Sm).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let Some(entry) = worker::entry(&id) else { return };
                            let connector = Connector::from_entry(entry, local);
                            this.ws_save(&entry.name, cx, move |co, _| worker::add_connector(co, connector));
                        }),
                    ),
                )
            };
            // What Run locally means, on its tooltip rather than in the row.
            let local_tip = entry.server.local.as_ref().map(|local| match local.secrets.as_slice() {
                [] => "Runs on your Mac".to_string(),
                secrets => format!("Runs on your Mac · needs {} in your shell", secrets.join(", ")),
            });
            text_row(
                crate::shell::atoms::logos::connector_mark(&entry.id, &entry.name, 28.0).into_any_element(),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(entry.name.clone()))
                    .child(tag(if entry.status == "verified" { "Verified" } else { "Community" }, theme)),
                entry.description.clone(),
                div()
                    .flex()
                    .gap_1()
                    .children(local_tip.map(|tip| {
                        Tooltip::new(("catalog-local-tip", ix), tip).trigger(add("Run locally", format!("catalog-local-{ix}"), true))
                    }))
                    .child(add("Add", format!("catalog-add-{ix}"), false))
                    .into_any_element(),
                theme,
            )
        });
        let custom = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(160.0)).child(probed("ws-mcp-name", self.ws.mcp_name.clone())))
                    .child(div().flex_1().child(probed("ws-mcp-target", self.ws.mcp_target.clone())))
                    .child(probed(
                        "ws-mcp-save",
                        Button::new("ws-mcp-save", "Add").size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.ws_add_mcp(cx))),
                    )),
            )
            .children(self.ws.error.clone().map(|error| div().text_xs().text_color(theme.destructive).child(error)))
            .children(self.ws.notice.clone().map(|notice| div().text_xs().text_color(theme.muted_foreground).child(notice)));
        Some(ConnectorParts { added: added.collect(), listed: devin_row.into_iter().chain(listed).collect(), custom })
    }

    /// Settings › Skills library: the skills.sh library and which workers have each.
    pub(in crate::shell) fn library_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mono: SharedString = crate::tokens::fonts::mono(cx);
        let library = skills::home().map(|home| skills::level_skills(&skills::store(&home))).unwrap_or_default();
        let company = self.current_company();
        let rows = library.iter().map(|skill| {
            let users: Vec<String> = company
                .map(|c| c.profiles.iter().filter(|p| p.skills.iter().any(|(n, _)| *n == skill.name)).map(|p| p.name.clone()).collect())
                .unwrap_or_default();
            let users = div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(if users.is_empty() { "no bot".to_string() } else { users.join(", ") })
                .into_any_element();
            let title = div().text_sm().child(skill.name.clone());
            match &skill.description {
                Some(description) => text_row(initials_tile(&skill.name, theme), title, description.clone(), users, theme),
                None => row(initials_tile(&skill.name, theme), title, crate::shell::display_path(&skill.path), users, &mono, theme),
            }
        });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(if library.is_empty() {
                div().text_sm().text_color(theme.muted_foreground).child("The library is empty. Skills installed with skills.sh show here.")
            } else {
                div().flex().flex_col().children(rows)
            })
            .child(
                div().child(Button::new("library-browse", "Browse skills.sh").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(
                    cx.listener(|_, _, _, cx| cx.open_url("https://skills.sh")),
                )),
            )
            .into_any_element()
    }

    /// Settings › You: who reports to you and what waits for you.
    pub(in crate::shell) fn you_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let reports: Vec<String> = company.profiles.iter().filter(|p| p.reports_to == GOD).map(|p| p.name.clone()).collect();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().flex().items_center().gap_4().child(crate::shell::molecules::foxes::you_avatar(56.0, theme)).child(
                div().flex().flex_col().gap_1().child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("You")).child(
                    div().text_sm().text_color(theme.muted_foreground).child(reports_line(&reports)),
                ),
            ))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "Questions, approvals and hires from your bots come to Needs you. Your picture is avatar.png in Loomfox's folder.",
            ))
            .child(div().flex().gap_2().child(
                Button::new("you-shell", "Open a shell").variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.close_settings(cx);
                        this.open_your_shell(window, cx);
                    },
                )),
            ))
            // Your own agent sessions browse as you: the same rules bots have, kept for you.
            .when(self.ws.worker == GOD, |this| {
                let mono: SharedString = crate::tokens::fonts::mono(cx);
                let rules = self.ws.browser.clone();
                this.child(div().pt_4().child(section("Browser", None, theme).child(self.ws_browser("Your session", "your session", &rules, &mono, theme, cx))))
            })
            .into_any_element()
    }

    /// The You page: points the shared editor at your browser rules (`GOD`).
    pub(in crate::shell) fn load_you_settings(&mut self) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        self.ws.worker = GOD.to_string();
        self.ws.browser = browser::browser(&company, GOD).unwrap_or_default();
        self.ws.site_adding = false;
        self.ws.sign_adding = false;
        self.ws.site_open = None;
        self.ws.other_open = false;
        self.ws.error = None;
        self.ws.notice = None;
    }
}

/// Who reports to you, in a sentence that agrees in number: "Rae reports to you.", "Rae and Kit
/// report to you.", "Rae, Kit and Ivo report to you."
fn reports_line(names: &[String]) -> String {
    match names {
        [] => "No one reports to you yet.".into(),
        [one] => format!("{one} reports to you."),
        [rest @ .., last] => format!("{} and {last} report to you.", rest.join(", ")),
    }
}

/// See [`Shell::connector_parts`].
pub(in crate::shell) struct ConnectorParts {
    pub added: Vec<AnyElement>,
    pub listed: Vec<AnyElement>,
    pub custom: Div,
}

/// Where a connector's server is, in a line: its URL, or the command it runs (and the secrets
/// that command takes from your shell).
fn where_line(connector: &Connector) -> String {
    match connector.server() {
        Some(Server::Http { url, bearer_env: None, .. }) => url,
        Some(Server::Http { url, bearer_env: Some(name), .. }) => format!("needs {name} in your shell · {url}"),
        Some(Server::Stdio { command, args, secrets, .. }) => {
            let command = std::iter::once(command).chain(args).collect::<Vec<_>>().join(" ");
            // The part that matters first, so a narrow row keeps it.
            match secrets.as_slice() {
                [] if connector.local => format!("Runs on your Mac · {command}"),
                [] => command,
                secrets => format!("Runs on your Mac · needs {} in your shell · {command}", secrets.join(", ")),
            }
        },
        None => "not in the connectors list any more".into(),
    }
}

/// "Name" and "npx -y server" or "https://…" as a connector.
fn parse_target(name: &str, target: &str) -> Result<Connector, String> {
    if name.trim().is_empty() {
        return Err("Give the server a name.".into());
    }
    if target.starts_with("http://") || target.starts_with("https://") {
        return Ok(Connector { name: name.into(), url: target.into(), ..Connector::default() });
    }
    let mut words = target.split_whitespace().map(str::to_string);
    let command = words.next().ok_or("Enter the command that starts the server, or its URL.")?;
    Ok(Connector { name: name.into(), command, args: words.collect(), ..Connector::default() })
}

/// A page section: its heading (with a count) over its rows.
pub(in crate::shell) fn section(title: &str, count: Option<usize>, theme: &Theme) -> gpui::Div {
    div().flex().flex_col().gap_3().child(
        div()
            .flex()
            .items_baseline()
            .gap_2()
            .pb_1()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
            .children(count.map(|n| div().text_xs().text_color(theme.muted_foreground).child(n.to_string()))),
    )
}

/// A form field: its label (and an action on its right, like "Suggest") on a 24px line, 6px
/// above the control. The Hire page builds every field with it, so labels
/// and controls line up across a row's columns.
pub(in crate::shell) fn field(label: impl Into<SharedString>, action: Option<AnyElement>, control: impl IntoElement, theme: &Theme) -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(label.into()))
                .children(action),
        )
        .child(control)
}

/// A row of fields in equal columns, 16px apart: the form's grid.
pub(in crate::shell) fn field_row(columns: u16) -> gpui::Div {
    div().grid().grid_cols(columns).gap_4()
}

/// A choice of agent: its mark on a 24px tile with the same 6px around it on every side, and
/// the tool's name as its maker writes it.
pub(in crate::shell) fn agent_choice(
    id: impl Into<gpui::ElementId>,
    agent: &str,
    label: &str,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .h(px(36.0))
        .pl(px(5.0))
        .pr_3()
        .rounded(px(10.0))
        .border_1()
        .border_color(if on { brand::fox_orange() } else { theme.border })
        .when(on, |this| this.bg(gpui::rgb(0x1d1711)))
        .when(!on, |this| this.hover(|style| style.bg(brand::panel_raised())))
        .cursor_pointer()
        .child(crate::shell::atoms::logos::agent_mark(agent, label, 24.0))
        .child(div().text_sm().child(label.to_string()))
}

/// A pill to pick (a role, an example brief, an approval): 28px tall wherever it is.
pub(in crate::shell) fn pill_chip(id: impl Into<gpui::ElementId>, text: impl Into<SharedString>, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(28.0))
        .px_3()
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(if on { brand::fox_orange() } else { theme.border })
        .when(on, |this| this.bg(gpui::rgb(0x1d1711)))
        .when(!on, |this| this.hover(|style| style.bg(brand::panel_raised())))
        .text_xs()
        .cursor_pointer()
        .child(text.into())
}

/// A select's trigger, as wide as its column: the value, and a chevron at the right end.
pub(in crate::shell) fn select_trigger(id: &'static str, value: impl Into<SharedString>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w_full()
        .h(px(32.0))
        .px_2p5()
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .child(div().flex_1().min_w_0().truncate().text_sm().child(value.into()))
        .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground))
}

pub(in crate::shell) fn tag(text: &'static str, theme: &Theme) -> gpui::Div {
    div().px_2().rounded(px(6.0)).border_1().border_color(theme.border).text_xs().text_color(theme.muted_foreground).child(text)
}

pub(in crate::shell) fn initials_tile(name: &str, theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .bg(brand::panel_raised())
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(loomfox_core::initials(&name.replace(['-', '_'], " ")))
        .into_any_element()
}

/// A settings row whose subline is prose (a description), in the body font.
pub(in crate::shell) fn text_row(tile: AnyElement, title: impl IntoElement, line: String, control: AnyElement, theme: &Theme) -> AnyElement {
    row_in(tile, title, line, control, None, theme)
}

/// A settings row: tile, title, a mono subline (a command or path), and a control on the right.
pub(in crate::shell) fn row(tile: AnyElement, title: impl IntoElement, line: String, control: AnyElement, mono: &SharedString, theme: &Theme) -> AnyElement {
    row_in(tile, title, line, control, Some(mono.clone()), theme)
}

fn row_in(tile: AnyElement, title: impl IntoElement, line: String, control: AnyElement, font: Option<SharedString>, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(theme.border.opacity(0.5))
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(title)
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .when_some(font, |this, font| this.font_family(font))
                        .text_color(theme.muted_foreground)
                        .child(line),
                ),
        )
        .child(control)
        .into_any_element()
}

fn policy_label(policy: Policy) -> &'static str {
    match policy {
        Policy::Own => "On its own",
        Policy::Ask => "Ask me",
        Policy::Never => "Never",
    }
}

fn site_label(policy: Policy) -> &'static str {
    match policy {
        Policy::Own => "Allowed",
        Policy::Ask => "Ask first",
        Policy::Never => "Blocked",
    }
}

#[cfg(test)]
mod tests {
    use super::reports_line;

    #[test]
    fn who_reports_to_you_agrees_in_number() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(reports_line(&[]), "No one reports to you yet.");
        assert_eq!(reports_line(&names(&["Rae"])), "Rae reports to you.");
        assert_eq!(reports_line(&names(&["Rae", "Kit"])), "Rae and Kit report to you.");
        assert_eq!(reports_line(&names(&["Rae", "Kit", "Ivo"])), "Rae, Kit and Ivo report to you.");
    }
}
