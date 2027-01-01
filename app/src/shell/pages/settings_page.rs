//! Settings as a full page: a sidebar (Back to app, search, the setup checklist, Loomfox's own
//! pages and one per project) beside the page picked there. The sidebar follows Orca's
//! `SettingsSidebar`, and a project's page its `RepositoryPane` with `RepositoryIconPicker` and
//! `RepositoryAgentTrustSection` (MIT, see THIRD_PARTY_NOTICES.md).

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
};
use loomfox_core::project::{IconKind, ProjectIcon, initials};

use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::molecules::project_tile::{ICONS, SWATCHES, auto_swatch, tile};
use crate::tokens::brand;
use crate::tokens::icons::{ARROW_LEFT, BELL, BOOK_OPEN, BUILDING_2, COPY, FOLDER_OPEN, HARD_DRIVE, LANGUAGES, IMAGE, ROTATE_CCW, PLUG, SEARCH, SETTINGS, SHIELD, SMARTPHONE, SQUARE_TERMINAL, TRASH_2, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::scroll_area::ScrollArea;
use crate::ui::switch::Switch;

/// The emoji a project's icon can be: a short, plain set rather than a full picker.
const EMOJI: [&str; 24] = [
    "🚀", "🦊", "🌱", "🔥", "⚡", "🧪", "📦", "🛠", "🎨", "📚", "🧭", "🌍", "🔒", "🤖", "💬", "📈", "🧩", "🎯", "🏠", "⭐",
    "🍀", "🌙", "🎵", "🐙",
];

/// Settings' pages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::shell) enum SettingsSection {
    /// Settings › General: the app's language.
    General,
    Agents,
    /// Settings › Globes.
    Globes,
    Setup,
    /// A project, by its index in the company.
    Project(usize),
    You,
    /// The company itself: its name.
    Company,
    Connectors,
    Library,
    Storage,
    Notifications,
    /// Settings › Computers & phones: the Loomfox Cloud computer, and pairing phones with this Mac.
    Devices,
    /// Settings › Access: what you let every bot do.
    Access,
}

/// What Remove on a row of Settings › Access takes back.
enum Revoke {
    /// "Every bot".
    Everyone,
    /// A bot's access to all the company's channel folders.
    Bot(String),
    /// A bot's access to one folder (as grants key it).
    Folder(String, String),
    /// Claude Code's trust of a folder Loomfox wrote that no bot stands behind any more.
    Left(String),
    /// A bot's Always allow for one exact command in one folder (bot, folder, command).
    Command(String, String, String),
    /// A bot's Always allow for one of the agent's own tools (bot, tool, and for a file tool its folder).
    Tool(String, String, String),
    /// A bot's Always allow for one of its connectors (bot, server, its name).
    Connector(String, String, String),
    /// Always allow for a program, for every bot.
    Program(String),
}

impl Shell {
    /// The page Settings shows.
    pub(in crate::shell) fn settings_section(&self) -> SettingsSection {
        if let Some(page) = self.ws.page {
            return page;
        }
        match self.projects.settings_project {
            Some(ix) => SettingsSection::Project(ix),
            None if self.onboarding.settings_page => SettingsSection::Setup,
            None => SettingsSection::Agents,
        }
    }

    /// Opens Settings at `section`.
    pub(in crate::shell) fn open_settings_section(&mut self, section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) {
        self.ws.page = match section {
            SettingsSection::General
            | SettingsSection::Globes
            | SettingsSection::You
            | SettingsSection::Company
            | SettingsSection::Connectors
            | SettingsSection::Library
            | SettingsSection::Storage
            | SettingsSection::Notifications
            | SettingsSection::Devices
            | SettingsSection::Access => Some(section),
            _ => None,
        };
        self.ws.error = None;
        self.ws.notice = None;
        self.cloud.view = crate::shell::pages::cloud_computer::CloudView::Row;
        self.cloud.cancel_open = false;
        self.agent_settings.open = true;
        self.onboarding.settings_page = section == SettingsSection::Setup;
        self.projects.settings_project = match section {
            SettingsSection::Project(ix) => Some(ix),
            _ => None,
        };
        match section {
            SettingsSection::Setup => self.check_setup(cx),
            SettingsSection::Project(ix) => {
                let project = self.company_view().and_then(|company| company.projects.get(ix));
                let setup = project
                    .map(|project| loomfox_core::worktree_setup::configured(&loomfox_core::Project::open(&project.path)))
                    .unwrap_or_default();
                let name = project.map(|project| project.name.clone()).unwrap_or_default();
                let letters = project
                    .and_then(|project| project.icon.as_ref())
                    .filter(|icon| icon.kind == IconKind::Letters && !icon.value.is_empty())
                    .map(|icon| icon.value.clone())
                    .unwrap_or_default();
                let hex = project
                    .and_then(|project| project.icon.as_ref())
                    .and_then(|icon| icon.color.clone())
                    .filter(|color| color.starts_with('#'))
                    .unwrap_or_default();
                self.projects.settings_tab = project
                    .and_then(|project| project.icon.as_ref())
                    .and_then(|icon| IconKind::ALL.iter().position(|kind| *kind == icon.kind))
                    .unwrap_or(0);
                self.projects.settings_name.update(cx, |input, cx| input.set_text(name, window, cx));
                self.projects.settings_letters.update(cx, |input, cx| input.set_text(letters, window, cx));
                self.projects.settings_hex.update(cx, |input, cx| input.set_text(hex, window, cx));
                self.projects.settings_error = None;
                self.projects.settings_setup.update(cx, |input, cx| input.set_text(setup.command, window, cx));
                self.projects.settings_copy.update(cx, |input, cx| input.set_text(setup.copy.join(", "), window, cx));
                self.projects.setup_error = None;
                self.review_project_setup(ix);
            },
            SettingsSection::Storage => self.refresh_storage(cx),
            SettingsSection::Globes => self.open_globe_settings(cx),
            SettingsSection::You => self.load_you_settings(),
            SettingsSection::Company => {
                let name = self.current_company().map(|company| company.name.clone()).unwrap_or_default();
                self.projects.company_name.update(cx, |input, cx| input.set_text(name, window, cx));
                self.projects.company_error = None;
            },
            SettingsSection::General
            | SettingsSection::Agents
            | SettingsSection::Connectors
            | SettingsSection::Library
            | SettingsSection::Notifications
            | SettingsSection::Devices => {},
            SettingsSection::Access => self.check_access(cx),
        }
        cx.notify();
    }

    /// Settings › General: the language the app speaks. Automatic follows the system's preferred
    /// languages; a pick applies at once, without a restart.
    fn general_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::i18n::Language;
        let current = self.projects.state.view.language;
        let radio = |on: bool| {
            div()
                .flex_none()
                .size(px(16.0))
                .rounded_full()
                .border_1()
                .border_color(if on { brand::fox_orange() } else { theme.border })
                .flex()
                .items_center()
                .justify_center()
                .when(on, |this| this.child(div().size(px(8.0)).rounded_full().bg(brand::fox_orange())))
        };
        // Each language by its own name, so it can be found whatever the app speaks now.
        let choices: [(&'static str, Language, SharedString); 3] = [
            ("settings-language-auto", Language::Automatic, t!("settings.language_automatic").into()),
            ("settings-language-en", Language::English, "English".into()),
            ("settings-language-ko", Language::Korean, "한국어".into()),
        ];
        let rows = choices.into_iter().map(|(id, language, label)| {
            div().flex().child(probed(
                id,
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .cursor_pointer()
                    .child(radio(current == language))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| this.set_language(language, window, cx))),
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t!("settings.language")))
            .child(div().text_sm().text_color(theme.muted_foreground).child(t!("settings.language_line")))
            .child(div().pt_2().flex().flex_col().children(rows))
            .into_any_element()
    }

    /// Saves the language and redraws the app in it, inputs' placeholders too.
    fn set_language(&mut self, language: crate::i18n::Language, window: &mut Window, cx: &mut Context<Self>) {
        self.projects.state.view.language = language;
        self.projects.state.save();
        crate::i18n::apply(language);
        self.relabel_inputs(cx);
        window.refresh();
        cx.notify();
    }

    /// Sets the placeholders of the inputs made once at start to the app's language.
    pub(in crate::shell) fn relabel_inputs(&mut self, cx: &mut Context<Self>) {
        let inputs = [
            (self.menu.search.clone(), t!("search.placeholder")),
            (self.activity.search.clone(), t!("activity.filter_placeholder")),
            (self.budgets.query.clone(), t!("budgets.find_bot")),
            (self.commands.query.clone(), t!("commands.search")),
            (self.projects.clone.query.clone(), t!("clone.search")),
            (self.projects.forms.empty_name.clone(), t!("forms.project_name")),
            (self.projects.forms.group_name.clone(), t!("sidebar.new_group")),
            (self.panes.rename.name.clone(), t!("tabs.rename_placeholder")),
            (self.projects.group_name.clone(), t!("sidebar.group_name")),
            (self.commands.form.label.clone(), t!("commands.label_placeholder")),
        ];
        for (input, text) in inputs {
            input.update(cx, |input, cx| input.set_placeholder(text, cx));
        }
        self.files.update(cx, |files, cx| files.relabel(cx));
    }

    /// Back to the app from Settings.
    pub(in crate::shell) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.ws.page = None;
        self.agent_settings.open = false;
        self.projects.settings_project = None;
        self.refocus = true;
        cx.notify();
    }

    /// How many of the setup checklist's steps are done, of how many.
    pub(in crate::shell) fn setup_counts(&self) -> Option<(usize, usize)> {
        let status = self.onboarding.status.as_ref()?;
        // "Opens in" isn't a step: it has a default, so it's a preference, not counted.
        let done = [
            !self.companies.is_empty(),
            status.found().next().is_some(),
            status.cli_done(),
            status.skills_done(),
        ];
        Some((done.iter().filter(|done| **done).count(), done.len()))
    }

    /// Settings in place of the app: its sidebar and the page picked there. Escape goes back.
    pub(in crate::shell) fn settings_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let section = self.settings_section();
        let page = match section {
            SettingsSection::General => self.page_frame(&t!("settings.general"), None, self.general_page(theme, cx), theme),
            SettingsSection::Agents => self.page_frame(
                "Agents",
                Some(format!("Agents the + menu can start. Saved in {}.", self.agents_file())),
                self.agents_page(theme, cx),
                theme,
            ),
            SettingsSection::Globes => self.globes_page(theme, cx),
            SettingsSection::Setup => self.page_frame(
                "Setup",
                Some("The loomfox command, the Loomfox skills and the rest of first-run setup.".into()),
                self.setup_page(theme, cx),
                theme,
            ),
            SettingsSection::Project(ix) => self.project_page(ix, theme, cx),
            // Hire is its two steps, a dialog over this page ([`Shell::hire_onboard`]).
            SettingsSection::You => self.page_frame("You", None, self.you_page(theme, cx), theme),
            SettingsSection::Company => self.page_frame(
                "Company",
                Some("The company's own settings. Each bot has its settings on its own page.".into()),
                self.company_settings_page(theme, cx),
                theme,
            ),
            // Bots | Your agents, with its own heading (pages::mcp_agents).
            SettingsSection::Connectors => self.connectors_section(theme, cx),
            SettingsSection::Storage => self.page_frame(
                "Storage",
                Some("What Loomfox keeps on disk for your companies and projects, and what it clears on its own.".into()),
                self.storage_page(theme, cx),
                theme,
            ),
            SettingsSection::Notifications => self.page_frame(
                "Notifications",
                Some("Everything always lands in the bell. Choose where else it reaches you.".into()),
                self.notifications_page(theme, cx),
                theme,
            ),
            SettingsSection::Devices if self.cloud.view == crate::shell::pages::cloud_computer::CloudView::Details => self.cloud_details_page(theme, cx),
            SettingsSection::Devices => self.page_frame(
                &t!("devices.title"),
                Some(t!("phones.line").to_string()),
                self.phones_page(theme, cx),
                theme,
            ),
            SettingsSection::Access => self.page_frame(
                "Access",
                Some("Everything bots need from you, and what you let them do without asking again.".into()),
                div().flex().flex_col().gap(px(28.0)).child(self.access_checkup(theme, cx)).child(self.access_page(theme, cx)).into_any_element(),
                theme,
            ),
            SettingsSection::Library => self.page_frame(
                "Skills library",
                Some("Skills installed with skills.sh, in ~/.agents/skills. Give them to a bot on its Skills & memories tab.".into()),
                self.library_page(theme, cx),
                theme,
            ),
        };
        div()
            .id("settings-page")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match (event.keystroke.key.as_str(), event.keystroke.modifiers.platform) {
                    ("escape", false) if this.globe_settings.renaming.is_some() => this.cancel_globe_rename(cx),
                    ("escape", false) => this.close_settings(cx),
                    ("f", true) => {
                        let handle = gpui::Focusable::focus_handle(this.projects.settings_search.read(cx), cx);
                        window.focus(&handle, cx);
                    },
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(self.settings_sidebar(section, theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        ScrollArea::new("settings-page-scroll")
                            .track_scroll(&self.ws.scroll)
                            .flex_1()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(match section {
                                        SettingsSection::Globes => 960.0,
                                        // Your agents is a table of five columns.
                                        SettingsSection::Connectors if self.mcp.agents_tab => 1040.0,
                                        _ => 720.0,
                                    }))
                                    .px_8()
                                    .py_6()
                                    .child(page),
                            ),
                    )

            )
            .into_any_element()
    }

    /// A page's heading, its line, and the page.
    fn page_frame(&self, title: &str, line: Option<String>, body: AnyElement, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                    .children(line.map(|line| div().text_sm().text_color(theme.muted_foreground).child(line))),
            )
            .child(body)
            .into_any_element()
    }

    /// Settings' sidebar.
    fn settings_sidebar(&self, section: SettingsSection, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let query = self.projects.settings_search.read(cx).text().to_lowercase();
        let query = query.trim().to_string();
        let shown = |words: &[&str]| query.is_empty() || words.iter().any(|word| word.to_lowercase().contains(&query));
        let nav_row = |id: SharedString, on: bool, lead: AnyElement, label: String, line: Option<&str>| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .text_sm()
                .when(on, |this| this.bg(brand::panel_raised()).font_weight(FontWeight::MEDIUM))
                .when(!on, |this| this.text_color(theme.foreground.opacity(0.6)))
                .hover(|style| style.bg(brand::panel_raised()).text_color(theme.foreground))
                .child(lead)
                .child(div().min_w_0().truncate().child(label))
                .children(line.map(|line| {
                    div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(line.to_string())
                }))
        };
        let group_label = |text: &str| {
            div()
                .px_3()
                .pb_1()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(text.to_string())
        };
        let mut loomfox = Vec::new();
        if shown(&["general", "language", "english", "korean", "일반", "언어", "한국어"]) {
            loomfox.push(probed(
                "settings-tab-general",
                nav_row(
                    "settings-tab-general".into(),
                    section == SettingsSection::General,
                    icon(LANGUAGES).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    t!("settings.general").into(),
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::General, window, cx))),
            ));
        }
        if shown(&["runtimes", "agents", "claude", "codex", "command", "custom runtime", "custom agent"]) {
            loomfox.push(probed(
                "settings-tab-0",
                nav_row(
                    "settings-tab-0".into(),
                    section == SettingsSection::Agents,
                    icon(SETTINGS).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Agents".into(),
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings_section(SettingsSection::Agents, window, cx)
                })),
            ));
        }
        if shown(&["globes", "globe", "account", "rename", "trash", "launch"]) {
            loomfox.push(probed(
                "settings-tab-globes",
                nav_row(
                    "settings-tab-globes".into(),
                    section == SettingsSection::Globes,
                    crate::shell::atoms::starburst::starburst(crate::data::active_hue(), 16.0),
                    "Globes".into(),
                    None,
                )
                .child(div().ml_auto().flex_none().text_xs().text_color(theme.muted_foreground).child(self.globes.len().to_string()))
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Globes, window, cx))),
            ));
        }
        if self.company_view().is_some() && shown(&["company", "rename", "name"]) {
            let name = self.company_view().map(|company| company.name.clone()).unwrap_or_default();
            loomfox.push(probed(
                "settings-company",
                nav_row(
                    "settings-company".into(),
                    section == SettingsSection::Company,
                    icon(BUILDING_2).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Company".into(),
                    Some(&name),
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Company, window, cx))),
            ));
        }
        if shown(&["setup", "command", "skill", "path", "company"]) {
            loomfox.push(probed(
                "settings-tab-1",
                nav_row(
                    "settings-tab-1".into(),
                    section == SettingsSection::Setup,
                    icon(SQUARE_TERMINAL).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Setup".into(),
                    Some("command and skills"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Setup, window, cx))),
            ));
        }
        let connector_count = self.company_view().map(|company| loomfox_core::worker::connectors(&company.path).len()).unwrap_or(0);
        let library_count = loomfox_core::skills::home()
            .map(|home| loomfox_core::skills::level_skills(&loomfox_core::skills::store(&home)).len())
            .unwrap_or(0);
        let count = |n: usize| div().ml_auto().flex_none().text_xs().text_color(theme.muted_foreground).child(n.to_string());
        if shown(&["connectors", "mcp", "server", "github", "stripe"]) {
            loomfox.push(probed(
                "settings-tab-2",
                nav_row(
                    "settings-tab-2".into(),
                    section == SettingsSection::Connectors,
                    icon(PLUG).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Connectors".into(),
                    None,
                )
                .child(count(connector_count))
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Connectors, window, cx))),
            ));
        }
        if shown(&["storage", "disk", "cleanup", "worktrees", "trash"]) {
            let used = self.storage.usage.as_ref().map(|usage| loomfox_core::cleanup::human_bytes(usage.loomfox_total()));
            loomfox.push(probed(
                "settings-tab-storage",
                nav_row(
                    "settings-tab-storage".into(),
                    section == SettingsSection::Storage,
                    icon(HARD_DRIVE).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Storage".into(),
                    None,
                )
                .children(used.map(|used| div().ml_auto().flex_none().text_xs().text_color(theme.muted_foreground).child(used)))
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Storage, window, cx))),
            ));
        }
        if shown(&["notifications", "bell", "dock", "badge", "mute", "alert"]) {
            loomfox.push(probed(
                "settings-tab-notifications",
                nav_row(
                    "settings-tab-notifications".into(),
                    section == SettingsSection::Notifications,
                    icon(BELL).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Notifications".into(),
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings_section(SettingsSection::Notifications, window, cx)
                })),
            ));
        }
        if shown(&["computers", "computer", "cloud", "pro", "phones", "phone", "mobile", "iphone", "pair", "qr"]) {
            loomfox.push(probed(
                "settings-tab-devices",
                nav_row(
                    "settings-tab-devices".into(),
                    section == SettingsSection::Devices,
                    icon(SMARTPHONE).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    t!("devices.title").to_string(),
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Devices, window, cx))),
            ));
        }
        if shown(&["access", "folders", "trust", "allow", "permission"]) {
            loomfox.push(probed(
                "settings-tab-access",
                nav_row(
                    "settings-tab-access".into(),
                    section == SettingsSection::Access,
                    icon(SHIELD).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Access".into(),
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Access, window, cx))),
            ));
        }
        if shown(&["skills", "library", "skills.sh"]) {
            loomfox.push(probed(
                "settings-tab-3",
                nav_row(
                    "settings-tab-3".into(),
                    section == SettingsSection::Library,
                    icon(BOOK_OPEN).size(px(16.0)).text_color(theme.muted_foreground).into_any_element(),
                    "Skills library".into(),
                    None,
                )
                .child(count(library_count))
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::Library, window, cx))),
            ));
        }
        // You, and Hire. Each bot has its settings on its own page.
        let mut workers: Vec<AnyElement> = Vec::new();
        if self.company_view().is_some() {
            if shown(&["you", "profile"]) {
                workers.push(probed(
                    "settings-you",
                    nav_row(
                        "settings-you".into(),
                        section == SettingsSection::You,
                        crate::shell::molecules::foxes::you_avatar(18.0, theme),
                        "You".into(),
                        Some("profile"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings_section(SettingsSection::You, window, cx))),
                ));
            }
            if shown(&["hire", "new bot"]) {
                workers.push(probed(
                    "settings-hire",
                    div()
                        .id("settings-hire")
                        .px_3()
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .text_sm()
                        .text_color(brand::apricot())
                        .cursor_pointer()
                        .hover(|style| style.bg(brand::panel_raised()))
                        .child("+ Hire a bot")
                        .on_click(cx.listener(|this, _, window, cx| this.open_hire(None, window, cx))),
                ));
            }
        }
        let projects: Vec<AnyElement> = self
            .company_view()
            .map(|company| {
                company
                    .projects
                    .iter()
                    .enumerate()
                    .filter(|(_, project)| {
                        shown(&[project.name.as_str(), "project", "icon", "trust", "hooks", "editor", "remove"])
                    })
                    .map(|(ix, project)| {
                        probed(
                            format!("settings-project-{ix}"),
                        nav_row(
                            SharedString::from(format!("settings-project-{ix}")),
                            section == SettingsSection::Project(ix),
                            crate::shell::molecules::project_tile::project_tile(project, 18.0),
                            project.name.clone(),
                            None,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_settings_section(SettingsSection::Project(ix), window, cx)
                        })),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let checklist = self.setup_counts().filter(|(done, total)| done < total).map(|(done, total)| {
            div()
                .px_3()
                .py_3()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    nav_row(
                        "settings-checklist".into(),
                        false,
                        progress_ring(done, total, 16.0, theme),
                        "Setup checklist".into(),
                        None,
                    )
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{done} of {total} done")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings_section(SettingsSection::Setup, window, cx)
                    })),
                )
        });
        div()
            .w(px(260.0))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .child(
                div().h(px(48.0)).flex_none().flex().items_center().px_3().border_b_1().border_color(theme.border).child(
                    probed(
                        "settings-back",
                        Button::new("settings-back", "Back to app")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Sm)
                            .full_width()
                            .leading(icon(ARROW_LEFT).size(px(16.0)).text_color(theme.muted_foreground))
                            .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx))),
                    ),
                ),
            )
            .child(
                div()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(32.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .child(icon(SEARCH).size(px(14.0)).text_color(theme.muted_foreground))
                            .child(div().flex_1().min_w_0().child(probed(
                                "settings-search",
                                self.projects.settings_search.clone().into_any_element(),
                            )))
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child("⌘F")),
                    ),
            )
            .children(checklist)
            .child(
                ScrollArea::new("settings-nav").flex_1().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_5()
                        .px_3()
                        .py_4()
                        .when(!loomfox.is_empty(), |this| {
                            this.child(div().flex().flex_col().gap_1().child(group_label("Loomfox")).children(loomfox))
                        })
                        .when(!workers.is_empty(), |this| {
                            this.child(div().flex().flex_col().gap_1().child(group_label("Bots")).children(workers))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(group_label("Projects"))
                                .when(projects.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .px_3()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(if query.is_empty() { "No projects added yet." } else { "No match." }),
                                    )
                                })
                                .children(projects),
                        ),
                ),
            )
            .into_any_element()
    }

    /// A project's settings: identity (name, icon, colour), agent folder trust, Open in, where it
    /// is, and Remove.
    fn project_page(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(project) = self.company_view().and_then(|company| company.projects.get(ix)) else {
            return div().child("This project is gone.").into_any_element();
        };
        let folder = project.external.clone().or_else(|| project.repo.clone()).unwrap_or_else(|| project.path.clone());
        let shown_path = crate::shell::display_path(&folder);
        let current = project.icon.clone();
        let color = current.as_ref().and_then(|icon| icon.color.clone());
        let section = |title: &str, line: Option<&str>, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .py_5()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                        .children(line.map(|line| div().text_xs().text_color(theme.muted_foreground).child(line.to_string()))),
                )
                .child(body)
                .into_any_element()
        };
        let label = |text: &str| div().text_xs().font_weight(FontWeight::MEDIUM).child(text.to_string());

        // Identity: the name, the icon with Reset, its colour, and the four kinds of icon.
        let name_field = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label("Display name"))
            .child(probed("ps-name", self.projects.settings_name.clone().into_any_element()));
        let icon_head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(tile(&project.name, current.as_ref(), 40.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(label("Project icon"))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(icon_label(current.as_ref()))),
            )
            .child(probed(
                "ps-reset",
                Button::new("ps-reset", "Reset")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .leading(icon(ROTATE_CCW).size(px(14.0)).text_color(theme.foreground))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.save_project_icon(ix, None, cx);
                        // Back to the Letters tab with empty fields, as a new project has.
                        this.open_settings_section(SettingsSection::Project(ix), window, cx);
                    })),
            ));
        let swatch = |id: String, fill: Hsla, on: bool, child: Option<AnyElement>| {
            div()
                .id(SharedString::from(id))
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .bg(fill)
                .border_2()
                .border_color(if on { theme.foreground } else { gpui::transparent_black() })
                .children(child)
        };
        let set_color = |color: Option<String>| {
            let base = current.clone();
            move |this: &mut Shell, cx: &mut Context<Shell>| {
                let icon = match base.clone() {
                    Some(mut icon) => {
                        icon.color = color.clone();
                        icon
                    },
                    // A colour on its own: the initials, in that colour.
                    None => ProjectIcon { kind: IconKind::Letters, value: String::new(), color: color.clone() },
                };
                this.save_project_icon(ix, Some(icon), cx);
            }
        };
        let auto_fg: Hsla = gpui::rgb(SWATCHES[auto_swatch(&project.name)].2).into();
        let mut colors = vec![{
            let pick = set_color(None);
            swatch("ps-color-auto".into(), gpui::transparent_black(), color.is_none(), Some(
                div().size(px(10.0)).rounded_full().bg(auto_fg).into_any_element(),
            ))
            .border_color(if color.is_none() { theme.foreground } else { theme.border })
            .on_click(cx.listener(move |this, _, _, cx| pick(this, cx)))
            .into_any_element()
        }];
        for (key, _, fg) in SWATCHES {
            let pick = set_color(Some(key.to_string()));
            colors.push(
                swatch(format!("ps-color-{key}"), gpui::rgb(fg).into(), color.as_deref() == Some(key), None)
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, cx)))
                    .into_any_element(),
            );
        }
        let custom = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().text_xs().text_color(theme.muted_foreground).child("Custom"))
            .child(div().w(px(96.0)).child(probed("ps-hex", self.projects.settings_hex.clone().into_any_element())));
        let color_row = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label("Color"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-color-", &bounds))
                    .children(colors)
                    .child(custom),
            );
        let tab = self.projects.settings_tab.min(IconKind::ALL.len() - 1);
        let tabs = div()
            .flex()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-tab-", &bounds))
            .children(["Letters", "Avatar", "Icon", "Emoji"].into_iter().enumerate().map(|(at, name)| {
                div()
                    .id(("ps-tab", at))
                    .px_3()
                    .py(px(6.0))
                    .cursor_pointer()
                    .text_sm()
                    .border_b_2()
                    .border_color(if at == tab { theme.foreground } else { gpui::transparent_black() })
                    .text_color(if at == tab { theme.foreground } else { theme.muted_foreground })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.projects.settings_tab = at;
                        cx.notify();
                    }))
                    .child(name)
            }));
        let pick = |id: String, on: bool, body: AnyElement| {
            div()
                .id(SharedString::from(id))
                .size(px(34.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .border_1()
                .border_color(if on { theme.foreground } else { theme.border })
                .when(on, |this| this.bg(brand::panel_raised()))
                .hover(|style| style.bg(brand::panel_raised()))
                .child(body)
        };
        let with = |kind: IconKind, value: String| ProjectIcon { kind, value, color: color.clone() };
        let panel: AnyElement = match IconKind::ALL[tab] {
            IconKind::Letters => {
                // Three suggestions from the name, then any two letters.
                let mut picks: Vec<String> = Vec::new();
                for text in letter_suggestions(&project.name) {
                    if !picks.contains(&text) {
                        picks.push(text);
                    }
                }
                let chosen = current.as_ref().filter(|icon| icon.kind == IconKind::Letters).map(|icon| icon.value.clone());
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-letters-", &bounds))
                    .children(picks.into_iter().map(|text| {
                        let on = chosen.as_deref() == Some(text.as_str());
                        let icon = with(IconKind::Letters, text.clone());
                        pick(format!("ps-letters-{text}"), on, tile(&project.name, Some(&icon), 26.0))
                            .on_click(cx.listener(move |this, _, _, cx| this.save_project_icon(ix, Some(icon.clone()), cx)))
                            .into_any_element()
                    }))
                    .child(div().w(px(72.0)).child(self.projects.settings_letters.clone()))
                    .into_any_element()
            },
            IconKind::Avatar => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(probed(
                    "ps-avatar",
                    Button::new("ps-avatar", "Choose an image…")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .leading(icon(IMAGE).size(px(14.0)).text_color(theme.foreground))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_project_avatar(ix, cx))),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("PNG, JPG or SVG. It's cropped to a square."),
                )
                .into_any_element(),
            IconKind::Icon => {
                let chosen = current.as_ref().filter(|icon| icon.kind == IconKind::Icon).map(|icon| icon.value.clone());
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-icon-", &bounds))
                    .children(ICONS.iter().map(|(key, data)| {
                        let on = chosen.as_deref() == Some(*key);
                        let icon_choice = with(IconKind::Icon, key.to_string());
                        pick(
                            format!("ps-icon-{key}"),
                            on,
                            icon(data).size(px(16.0)).text_color(theme.foreground).into_any_element(),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.save_project_icon(ix, Some(icon_choice.clone()), cx)
                        }))
                        .into_any_element()
                    }))
                    .into_any_element()
            },
            IconKind::Emoji => {
                let chosen = current.as_ref().filter(|icon| icon.kind == IconKind::Emoji).map(|icon| icon.value.clone());
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-emoji-", &bounds))
                    .children(EMOJI.iter().enumerate().map(|(at, emoji)| {
                        let on = chosen.as_deref() == Some(*emoji);
                        let icon_choice = with(IconKind::Emoji, emoji.to_string());
                        pick(format!("ps-emoji-{at}"), on, div().text_lg().child(emoji.to_string()).into_any_element())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save_project_icon(ix, Some(icon_choice.clone()), cx)
                            }))
                            .into_any_element()
                    }))
                    .into_any_element()
            },
        };
        let identity = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(name_field)
            .child(icon_head)
            .child(color_row)
            .child(div().flex().flex_col().gap_3().child(tabs).child(panel))
            .into_any_element();

        // Agent folder trust: trusted repositories run their own git hooks and filters.
        let trusted = project.repo.is_some() && !project.hooks_off;
        let trust = match project.repo.is_some() {
            false => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Only for projects with a git repository.")
                .into_any_element(),
            true => div()
                .flex()
                .gap_1()
                .p(px(3.0))
                .rounded(px(8.0))
                .bg(brand::panel())
                .border_1()
                .border_color(theme.border)
                .w_full()
                .max_w(px(360.0))
                .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-trust-", &bounds))
                .children([("Trust repository", true), ("Let agents ask", false)].into_iter().map(|(name, value)| {
                    let on = trusted == value;
                    div()
                        .id(SharedString::from(format!("ps-trust-{value}")))
                        .flex_1()
                        .flex()
                        .justify_center()
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_sm()
                        .when(on, |this| this.bg(brand::panel_raised()).font_weight(FontWeight::MEDIUM))
                        .when(!on, |this| this.text_color(theme.muted_foreground))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_project_trust(ix, value, cx)))
                        .child(name)
                }))
                .into_any_element(),
        };

        let worktree_setup = self.project_setup_section(ix, theme, cx);

        // Approved work: land on main when you approve, or merge and open pull requests yourself.
        let land_on_main = project.repo.is_some().then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(probed(
                    "ps-land",
                    Switch::new("ps-land", project.land_on_main.is_some())
                        .label(t!("panel.land_switch"))
                        .on_toggle(cx.listener(move |this, on: &bool, _, cx| this.set_project_land_on_main(ix, *on, cx))),
                ))
                .child(div().text_xs().text_color(theme.muted_foreground).child(if project.land_on_main.is_some() {
                    "When you approve a task, Loomfox merges its branch into main and pushes main to origin. If it can't, \
                     the task stays in review and Merge and Open pull request are there in Code mode."
                } else {
                    "When you approve a task it is marked done. You merge it or open a pull request yourself in Code mode."
                }))
                .into_any_element()
        });

        // Open in: the editor for this project, else the first one found.
        let editors = crate::shell::organisms::projects::installed_editors();
        let chosen_editor = project.editor.clone().or_else(|| editors.first().map(|name| name.to_string()));
        let open_in: AnyElement = if editors.is_empty() {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("No editor found in /Applications (Cursor, Visual Studio Code, Zed or Windsurf).")
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-editor-", &bounds))
                .children(editors.iter().map(|name| {
                    let on = chosen_editor.as_deref() == Some(*name);
                    let pick = name.to_string();
                    Button::new(SharedString::from(format!("ps-editor-{name}")), name.to_string())
                        .variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost })
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_project_editor(ix, &pick, cx)))
                        .into_any_element()
                }))
                .child(probed(
                    "ps-open",
                    Button::new("ps-open", "Open")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_project_in_editor(ix, cx))),
                ))
                .into_any_element()
        };

        let location = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(brand::panel())
                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(shown_path.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .on_children_prepainted(|bounds, _, _| crate::probe::record_all("ps-location-", &bounds))
                    .child({
                        let folder = folder.clone();
                        Button::new("ps-reveal", "Reveal in Finder")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .leading(icon(FOLDER_OPEN).size(px(14.0)).text_color(theme.foreground))
                            .on_click(cx.listener(move |this, _, _, cx| this.reveal(folder.clone(), cx)))
                    })
                    .child({
                        let text = folder.to_string_lossy().to_string();
                        Button::new("ps-copy", "Copy path")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Sm)
                            .leading(icon(COPY).size(px(14.0)).text_color(theme.foreground))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                                this.projects.settings_error = Some("Path copied.".into());
                                cx.notify();
                            }))
                    }),
            )
            .into_any_element();

        let remove = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Removing takes the project out of Loomfox. Its folder stays on disk."),
            )
            .child(probed(
                "ps-remove",
                Button::new("ps-remove", "Remove project…")
                    .variant(ButtonVariant::Destructive)
                    .size(ButtonSize::Sm)
                    .leading(icon(TRASH_2).size(px(14.0)).text_color(theme.destructive_foreground))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_remove_project(ix, window, cx))),
            ))
            .into_any_element();

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .pb_5()
                    .child(tile(&project.name, current.as_ref(), 32.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(shown_path),
                            ),
                    ),
            )
            .children(self.projects.settings_error.clone().map(|text| {
                div().pb_2().text_xs().text_color(theme.muted_foreground).child(text)
            }))
            .child(section("Identity", Some("How this project looks in the sidebar and in tabs."), identity))
            .child(section(
                "Agent folder trust",
                Some(
                    "Whether agents Loomfox starts in this project's worktrees skip their \"Do you trust this \
                     folder?\" question, and whether tasks run the repository's own git hooks and filters.",
                ),
                trust,
            ))
            .children(worktree_setup.map(|body| {
                section(
                    "Worktree setup",
                    Some(
                        "What each new worktree gets: files copied from the main checkout, then a command run \
                         there in a tab named Setup. Only you set these, here.",
                    ),
                    body,
                )
            }))
            .children(land_on_main.map(|body| {
                section("Approved work", Some("Bots always work on a branch of their own. This sets what your approval does with it."), body)
            }))
            .child(section("Open in", Some("The editor Open opens this project in."), open_in))
            .children(project.repo.is_some().then(|| {
                section(
                    "Cleanup",
                    Some("Whether Loomfox clears this project's worktrees on its own. Only the folders go; tasks and branches stay."),
                    self.project_cleanup(&project.path, theme, cx),
                )
            }))
            .child(section("Location", None, location))
            .child(section("Remove project", None, remove))
            .into_any_element()
    }

    /// Settings › Company: the name, saved on Return or Save.
    fn company_settings_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Name"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().max_w(px(360.0)).child(probed("company-name", self.projects.company_name.clone().into_any_element())))
                    .child(probed(
                        "company-name-save",
                        Button::new("company-name-save", "Save").size(ButtonSize::Sm).on_click(cx.listener(|this, _, _, cx| this.save_company_name(cx))),
                    )),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child("The rail, the top bar and your bots see the new name. Its folder keeps its id."))
            .children(self.projects.company_error.clone().map(|error| probed("company-name-error", crate::shell::templates::companies::error_line(error, theme))))
            .into_any_element()
    }

    /// Settings › Access: what you let bots do in folders unasked, widest first: every bot, a bot
    /// in all channel folders, a bot in one folder. Each has Remove, which takes back that grant
    /// and only it.
    fn access_page(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(company) = self.current_company() else { return div().into_any_element() };
        let path = company.path.clone();
        let name_of = |id: &str| company.fox_name(id);
        // (id, title, line, what Remove takes back)
        let mut rows: Vec<(String, String, String, Revoke)> = Vec::new();
        // Always allow for a program: yours, for every bot in every company, so listed first.
        for rule in loomfox_core::approval::program_rules::rules() {
            rows.push((
                format!("program-{}", rule.program),
                t!("access.program_title", program = rule.program).into_owned(),
                match rule.program.as_str() {
                    "gh" => t!("access.program_line_gh"),
                    "loomfox" => t!("access.program_line_loomfox"),
                    _ => t!("access.program_line"),
                }
                .into_owned(),
                Revoke::Program(rule.program),
            ));
        }
        if loomfox_core::folder_trust::everyone_trusted(&path) {
            rows.push(("every".into(), format!("Every bot in {}", company.name), "Can work in all the company's channel folders, bots hired later too.".into(), Revoke::Everyone));
        }
        let own: Vec<String> = loomfox_core::Company::open(&path)
            .map(|view| view.foxes().into_iter().filter(|fox| fox.trust_folders && !fox.pending).map(|fox| fox.id).collect())
            .unwrap_or_default();
        for id in own {
            rows.push((format!("bot-{id}"), name_of(&id), "Can work in all the company's channel folders.".into(), Revoke::Bot(id)));
        }
        for (ix, (bot, folder)) in company.folder_grants.iter().enumerate() {
            let place = std::path::Path::new(folder).file_name().map(|name| format!("#{}", name.to_string_lossy())).unwrap_or_else(|| folder.clone());
            rows.push((format!("folder-{ix}"), name_of(bot), format!("Can work in {place}\u{2019}s folder only."), Revoke::Folder(bot.clone(), folder.clone())));
        }
        let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
        for (ix, folder) in loomfox_core::folder_trust::left_trusted(&path, &claude_json).into_iter().enumerate() {
            rows.push((format!("left-{ix}"), folder.clone(), "Still trusted in Claude Code, though no bot has access any more.".into(), Revoke::Left(folder)));
        }
        // Always allow: one row per bot and exact command, in the UI font like the card shows it.
        for (ix, rule) in loomfox_core::approval::command_rules::rules(&path).into_iter().enumerate() {
            if !rule.tool.is_empty() {
                rows.push((
                    format!("tool-{ix}"),
                    t!("access.tool_title", who = name_of(&rule.fox), tool = rule.tool).into_owned(),
                    if rule.cwd.is_empty() {
                        t!("access.tool_line", tool = rule.tool).into_owned()
                    } else {
                        t!("access.tool_line_folder", tool = rule.tool, folder = loomfox_core::visible::escaped(&rule.cwd)).into_owned()
                    },
                    Revoke::Tool(rule.fox, rule.tool, rule.cwd),
                ));
                continue;
            }
            if !rule.connector.is_empty() {
                let connectors = loomfox_core::worker::worker_connectors(&path, &rule.fox);
                let name = connectors.iter().find(|(connector, _)| connector.id == rule.connector).map_or_else(|| rule.connector.clone(), |(connector, _)| connector.name.clone());
                rows.push((
                    format!("connector-{ix}"),
                    t!("access.connector_title", who = name_of(&rule.fox), name = name).into_owned(),
                    t!("access.connector_line", name = name).into_owned(),
                    Revoke::Connector(rule.fox, rule.connector, name),
                ));
                continue;
            }
            rows.push((
                format!("command-{ix}"),
                t!("access.cmd_title", who = name_of(&rule.fox), command = rule.command).into_owned(),
                t!("access.cmd_line", folder = loomfox_core::visible::escaped(&rule.cwd)).into_owned(),
                Revoke::Command(rule.fox, rule.cwd, rule.command),
            ));
        }
        if rows.is_empty() {
            return div().id("access-none").text_sm().text_color(theme.muted_foreground).child(t!("access.none")).into_any_element();
        }
        let list = rows.into_iter().map(|(id, title, line, revoke)| {
            let path = path.clone();
            let button_id: SharedString = if id == "every" { "access-remove".into() } else { format!("access-remove-{id}").into() };
            div()
                .id(SharedString::from(format!("access-{id}")))
                .flex()
                .items_center()
                .gap_3()
                .px_5()
                .py_4()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel_raised())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(line)),
                )
                .child(probed(
                    button_id.clone(),
                    Button::new(button_id, "Remove").size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| this.revoke_access(&path, &revoke, cx))),
                ))
        });
        div().flex().flex_col().gap_3().children(list).into_any_element()
    }

    /// Remove on a row of Settings › Access: takes back that grant, and says exactly what went.
    fn revoke_access(&mut self, company: &std::path::Path, revoke: &Revoke, cx: &mut Context<Self>) {
        use loomfox_core::folder_trust::{revoke_bot, revoke_everyone, revoke_folder};
        let claude_json = loomfox_core::folder_trust::user_claude_json().unwrap_or_default();
        let taken = match revoke {
            Revoke::Everyone => revoke_everyone(company, &claude_json),
            Revoke::Bot(bot) => revoke_bot(company, bot, &claude_json),
            Revoke::Folder(bot, folder) => revoke_folder(company, bot, folder, &claude_json),
            Revoke::Left(folder) => loomfox_core::folder_trust::remove_left(company, folder, &claude_json).map(|()| Default::default()),
            Revoke::Connector(bot, server, name) => {
                let who = self.current_company().map(|company| company.fox_name(bot)).unwrap_or_else(|| loomfox_core::fox::UNKNOWN_NAME.to_string());
                let line = match loomfox_core::approval::command_rules::remove_connector_rule(company, bot, server) {
                    Ok(_) => t!("access.connector_removed", who = who, name = name).into_owned(),
                    Err(error) => error,
                };
                self.flash(line, cx);
                self.reload(cx);
                cx.notify();
                return;
            },
            Revoke::Tool(bot, tool, folder) => {
                let who = self.current_company().map(|company| company.fox_name(bot)).unwrap_or_else(|| loomfox_core::fox::UNKNOWN_NAME.to_string());
                let line = match loomfox_core::approval::command_rules::remove_tool_rule(company, bot, tool, folder) {
                    Ok(_) => t!("access.tool_removed", who = who, tool = tool).into_owned(),
                    Err(error) => error,
                };
                self.flash(line, cx);
                self.reload(cx);
                cx.notify();
                return;
            },
            Revoke::Program(program) => {
                let line = match loomfox_core::approval::program_rules::remove(program) {
                    Ok(_) => t!("access.program_removed", program = program).into_owned(),
                    Err(error) => error,
                };
                self.flash(line, cx);
                self.reload(cx);
                cx.notify();
                return;
            },
            Revoke::Command(bot, folder, command) => {
                let who = self.current_company().map(|company| company.fox_name(bot)).unwrap_or_else(|| loomfox_core::fox::UNKNOWN_NAME.to_string());
                let line = match loomfox_core::approval::command_rules::remove_rule(company, bot, folder, command) {
                    Ok(_) => t!("access.cmd_removed", who = who, command = command).into_owned(),
                    Err(error) => error,
                };
                self.flash(line, cx);
                self.reload(cx);
                cx.notify();
                return;
            },
        };
        match taken {
            Ok(taken) => {
                let name_of = |id: &String| self.current_company().map(|company| company.fox_name(id)).unwrap_or_else(|| loomfox_core::fox::UNKNOWN_NAME.to_string());
                let names: Vec<String> = taken.bots.iter().map(name_of).collect();
                let line = match names.as_slice() {
                    [] => "Taken back. Access you gave bots one by one stays.".to_string(),
                    names => format!("Removed folder access for {}.", loomfox_core::approval::join_names(names)),
                };
                let folders: Vec<String> = taken
                    .folders
                    .iter()
                    .map(|(folder, _)| format!("#{}", std::path::Path::new(folder).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| folder.clone())))
                    .collect();
                let line = if folders.is_empty() { line } else { format!("{line} Took back Claude Code's trust of {}.", folders.join(", ")) };
                self.flash(line, cx);
            },
            Err(error) => self.flash(error, cx),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Return in Settings › Company's name: renames the company through its `company.toml`.
    pub(in crate::shell) fn save_company_name(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_company().map(|company| company.path.clone()) else { return };
        let name = self.projects.company_name.read(cx).text().to_string();
        self.projects.company_error = loomfox_core::project::rename_company(&path, &name).err();
        self.reload(cx);
        cx.notify();
    }

    /// Project `ix`'s company folder and id.
    fn settings_target(&self, ix: usize) -> Option<(std::path::PathBuf, String)> {
        let company = self.current_company()?;
        Some((company.path.clone(), company.projects.get(ix)?.id.clone()))
    }

    /// Saves project `ix`'s icon; None goes back to its initials in its name's colour.
    pub(in crate::shell) fn save_project_icon(&mut self, ix: usize, icon: Option<ProjectIcon>, cx: &mut Context<Self>) {
        let Some((company, id)) = self.settings_target(ix) else { return };
        self.projects.settings_error = loomfox_core::project::set_icon(&company, &id, icon.as_ref()).err();
        self.reload(cx);
        cx.notify();
    }

    /// Return in the Display name field.
    pub(in crate::shell) fn save_settings_name(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.settings_project else { return };
        let Some((company, id)) = self.settings_target(ix) else { return };
        let name = self.projects.settings_name.read(cx).text().to_string();
        self.projects.settings_error = loomfox_core::project::set_name(&company, &id, &name).err();
        self.reload(cx);
        cx.notify();
    }

    /// Return in the letters field: those letters, in the icon's colour.
    pub(in crate::shell) fn save_settings_letters(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.settings_project else { return };
        let letters = self.projects.settings_letters.read(cx).text().trim().to_string();
        if letters.is_empty() {
            return;
        }
        let color = self.settings_icon(ix).and_then(|icon| icon.color);
        self.save_project_icon(ix, Some(ProjectIcon { kind: IconKind::Letters, value: letters, color }), cx);
    }

    /// Return in the Custom colour field: a `#rrggbb` colour for the icon as it is.
    pub(in crate::shell) fn save_settings_hex(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.settings_project else { return };
        let text = self.projects.settings_hex.read(cx).text().trim().trim_start_matches('#').to_lowercase();
        if text.len() != 6 || !text.chars().all(|c| c.is_ascii_hexdigit()) {
            self.projects.settings_error = Some("A colour is six hex digits, like #ff9a4b.".into());
            cx.notify();
            return;
        }
        let icon = match self.settings_icon(ix) {
            Some(icon) => ProjectIcon { color: Some(format!("#{text}")), ..icon },
            None => ProjectIcon { kind: IconKind::Letters, value: String::new(), color: Some(format!("#{text}")) },
        };
        self.save_project_icon(ix, Some(icon), cx);
    }

    fn settings_icon(&self, ix: usize) -> Option<ProjectIcon> {
        self.current_company()?.projects.get(ix)?.icon.clone()
    }

    /// Avatar's "Choose an image…": a file prompt, then the image becomes the icon (copied into
    /// the project's folder). Checks pick `LOOMFOX_SCREENSHOT_PICK_IMAGE`.
    pub(in crate::shell) fn choose_project_avatar(&mut self, ix: usize, cx: &mut Context<Self>) {
        let color = self.settings_icon(ix).and_then(|icon| icon.color);
        #[cfg(feature = "screenshot")]
        if let Some(path) = std::env::var_os("LOOMFOX_SCREENSHOT_PICK_IMAGE") {
            let value = std::path::PathBuf::from(path).to_string_lossy().to_string();
            self.save_project_icon(ix, Some(ProjectIcon { kind: IconKind::Avatar, value, color }), cx);
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as icon".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let value = path.to_string_lossy().to_string();
            let _ = this.update(cx, |this, cx| {
                this.save_project_icon(ix, Some(ProjectIcon { kind: IconKind::Avatar, value, color }), cx)
            });
        })
        .detach();
    }

    /// Agent folder trust: Trust repository lets its hooks and filters run; Let agents ask
    /// takes that back.
    pub(in crate::shell) fn set_project_trust(&mut self, ix: usize, trust: bool, cx: &mut Context<Self>) {
        let Some(repo) = self.current_company().and_then(|company| company.projects.get(ix)).and_then(|p| p.repo.clone())
        else {
            return;
        };
        // Checks keep the user's own settings untouched: trust needs a folder of their own.
        let result = if cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_STATE_DIR").is_none() {
            Err("Set LOOMFOX_STATE_DIR to keep trust in a check.".to_string())
        } else if trust {
            loomfox_core::git::trust(&repo).map(|_| ())
        } else {
            loomfox_core::git::untrust(&repo)
        };
        self.projects.settings_error = result.err();
        self.reload(cx);
        self.review_project_setup(ix);
        cx.notify();
    }

    /// Settings › a project › Worktree setup: the command, the copy list, what each entry would
    /// do, and whether the command runs. None without a git repository.
    fn project_setup_section(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        use loomfox_core::worktree_setup::{Copy, Plan};
        let project = self.company_view().and_then(|company| company.projects.get(ix))?;
        project.repo.as_ref()?;
        let label = |text: &str| div().text_xs().font_weight(FontWeight::MEDIUM).child(text.to_string());
        let hint = |text: String| div().text_xs().text_color(theme.muted_foreground).child(text);
        let entries: Vec<AnyElement> = self
            .projects
            .setup_review
            .iter()
            .map(|(entry, state)| {
                let ok = *state == Copy::Copied;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .flex_none()
                            .bg(if ok { brand::ready() } else { brand::idle() }),
                    )
                    .child(div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(entry.clone()))
                    .child(div().text_color(theme.muted_foreground).child(if ok {
                        "copied into each new worktree".to_string()
                    } else {
                        let why = state.describe();
                        why.strip_prefix(&format!("{entry}: ")).map(str::to_string).unwrap_or(why)
                    }))
                    .into_any_element()
            })
            .collect();
        let status: AnyElement = match &self.projects.setup_plan {
            Some(Plan::Untrusted) => div()
                .flex()
                .items_center()
                .gap_3()
                .child(probed("ps-setup-untrusted", hint("Trust this project to run its setup.".into()).into_any_element()))
                .child(probed(
                    "ps-setup-trust",
                    Button::new("ps-setup-trust", "Trust repository")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_project_trust(ix, true, cx))),
                ))
                .into_any_element(),
            Some(Plan::Changed) => probed(
                "ps-setup-changed",
                hint("Changed outside Settings, so it doesn't run. Check it, then Save to use it.".into())
                    .into_any_element(),
            ),
            Some(Plan::Run(_)) => hint("Runs in a tab named Setup in each new worktree.".into()).into_any_element(),
            Some(Plan::Nothing) | None => hint("No command: new worktrees only get the files above.".into()).into_any_element(),
        };
        let saved = crate::shell::atoms::changes::confirm_label("ps-setup-saved", "Save", "Saved ✓", cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label("Copy from the main checkout"))
                        .child(probed("ps-copy-list", self.projects.settings_copy.clone().into_any_element()))
                        .child(hint("Comma-separated paths. Only files git ignores are copied, never over a file already there.".into())),
                )
                .children((!entries.is_empty()).then(|| div().flex().flex_col().gap_1().children(entries)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label("Setup command"))
                        .child(probed("ps-setup", self.projects.settings_setup.clone().into_any_element())),
                )
                .child(status)
                .children(self.projects.setup_error.clone().map(|error| {
                    probed("ps-setup-error", div().text_xs().text_color(theme.destructive).child(error).into_any_element())
                }))
                .child(div().flex().child(probed(
                    "ps-setup-save",
                    Button::new("ps-setup-save", saved)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Sm)
                        .on_click(cx.listener(|this, _, _, cx| this.save_project_setup(cx))),
                )))
                .into_any_element(),
        )
    }

    /// Reads what a new worktree of project `ix` would get from its setup.
    fn review_project_setup(&mut self, ix: usize) {
        let project = self.current_company().and_then(|company| company.projects.get(ix)).map(|project| project.path.clone());
        let (plan, review) = match project {
            Some(path) => {
                let project = loomfox_core::Project::open(path);
                (Some(loomfox_core::worktree_setup::plan(&project)), loomfox_core::worktree_setup::review(&project))
            },
            None => (None, Vec::new()),
        };
        self.projects.setup_plan = plan;
        self.projects.setup_review = review;
    }

    /// Save, or Return in either setup field: the command and copy list as shown, approved.
    pub(in crate::shell) fn save_project_setup(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.settings_project else { return };
        let Some((company, id)) = self.settings_target(ix) else { return };
        let command = self.projects.settings_setup.read(cx).text().to_string();
        let copy: Vec<String> = self
            .projects
            .settings_copy
            .read(cx)
            .text()
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect();
        // Checks keep the user's own settings untouched: approvals need a folder of their own.
        let result = if cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_STATE_DIR").is_none() {
            Err("Set LOOMFOX_STATE_DIR to save a setup in a check.".to_string())
        } else {
            loomfox_core::worktree_setup::save(&company, &id, &command, &copy).map(|_| ())
        };
        match result {
            Ok(()) => {
                self.projects.setup_error = None;
                crate::shell::atoms::changes::mark("ps-setup-saved");
            },
            Err(error) => self.projects.setup_error = Some(error),
        }
        self.review_project_setup(ix);
        cx.notify();
    }

    /// Land on main when approved, for project `ix`: on, approving a task merges and pushes it.
    pub(in crate::shell) fn set_project_land_on_main(&mut self, ix: usize, on: bool, cx: &mut Context<Self>) {
        let Some((company, id)) = self.settings_target(ix) else { return };
        self.projects.settings_error = loomfox_core::project::set_land_on_main(&company, &id, on).err();
        self.reload(cx);
        cx.notify();
    }

    /// Open in: the editor project `ix` opens in from now on.
    pub(in crate::shell) fn set_project_editor(&mut self, ix: usize, editor: &str, cx: &mut Context<Self>) {
        let Some((company, id)) = self.settings_target(ix) else { return };
        self.projects.settings_error = loomfox_core::project::set_editor(&company, &id, editor).err();
        self.reload(cx);
        cx.notify();
    }

    /// Opens project `ix`'s folder in its editor. Checks only say which, never opening an app.
    pub(in crate::shell) fn open_project_in_editor(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(project) = self.current_company().and_then(|company| company.projects.get(ix)) else { return };
        let editors = crate::shell::organisms::projects::installed_editors();
        let Some(editor) = project.editor.clone().filter(|name| editors.contains(&name.as_str())).or_else(|| {
            editors.first().map(|name| name.to_string())
        }) else {
            return;
        };
        let folder = project.external.clone().or_else(|| project.repo.clone()).unwrap_or_else(|| project.path.clone());
        if cfg!(feature = "screenshot") {
            self.projects.settings_error = Some(format!("Opened in {editor}."));
        } else if let Err(error) = loomfox_core::platform::command("open").arg("-a").arg(&editor).arg(&folder).spawn() {
            self.projects.settings_error = Some(format!("Couldn't open {editor}: {error}"));
        }
        cx.notify();
    }
}

/// What a project's icon is, in words.
fn icon_label(icon: Option<&ProjectIcon>) -> String {
    match icon {
        Some(ProjectIcon { kind: IconKind::Letters, value, .. }) if !value.is_empty() => format!("Letters \"{value}\""),
        Some(ProjectIcon { kind: IconKind::Avatar, .. }) => "Image".into(),
        Some(ProjectIcon { kind: IconKind::Icon, value, .. }) => format!("{value} icon"),
        Some(ProjectIcon { kind: IconKind::Emoji, value, .. }) => format!("{value} emoji"),
        _ => "Initials, in a colour from its name".into(),
    }
}

/// Up to three different letter pairs a name suggests: its initials, then its first letter with
/// each later letter (its last word's first, then in order).
pub(in crate::shell) fn letter_suggestions(name: &str) -> Vec<String> {
    let words: Vec<String> =
        name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_uppercase).collect();
    let letters: Vec<char> = words.concat().chars().collect();
    let Some(first) = letters.first().copied() else { return Vec::new() };
    let last_word = words.last().and_then(|word| word.chars().next()).filter(|_| words.len() > 1);
    let mut out: Vec<String> = Vec::new();
    for pair in std::iter::once(initials(name))
        .chain(last_word.map(|c| format!("{first}{c}")))
        .chain(letters.iter().skip(1).map(|c| format!("{first}{c}")))
    {
        if out.len() == 3 {
            break;
        }
        if !pair.is_empty() && !out.contains(&pair) {
            out.push(pair);
        }
    }
    out
}

/// A small ring filled `done` of `total` of the way round, as in Orca's setup guide.
pub(in crate::shell) fn progress_ring(done: usize, total: usize, size: f32, theme: &Theme) -> AnyElement {
    let track = theme.border;
    let fill = brand::fox_orange();
    let share = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = (f32::from(bounds.size.width.min(bounds.size.height)) / 2.0) - 1.5;
            let arc = |from: f32, to: f32| {
                let mut path = PathBuilder::stroke(px(2.0));
                let steps = 48;
                for step in 0..=steps {
                    let angle = from + (to - from) * step as f32 / steps as f32;
                    let at = point(center.x + px(radius * angle.cos()), center.y + px(radius * angle.sin()));
                    if step == 0 {
                        path.move_to(at);
                    } else {
                        path.line_to(at);
                    }
                }
                path.build().ok()
            };
            let start = -std::f32::consts::FRAC_PI_2;
            let full = std::f32::consts::TAU;
            if let Some(path) = arc(start, start + full) {
                window.paint_path(path, track);
            }
            if share > 0.0
                && let Some(path) = arc(start, start + full * share)
            {
                window.paint_path(path, fill);
            }
        },
    )
    .flex_none()
    .size(px(size))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::letter_suggestions;

    /// Settings › Access lists each Always allow rule for a program, and its Remove takes back
    /// that rule alone: bots ask before that program again.
    #[gpui::test]
    fn access_lists_program_rules_and_remove_takes_one_back(cx: &mut gpui::TestAppContext) {
        use loomfox_core::approval::program_rules;
        let dir = tempfile::tempdir().unwrap();
        loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
        let root = dir.path().join("loomfox");
        let company = root.join("globes/demo/companies/co");
        std::fs::create_dir_all(&company).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        program_rules::add(&["gh".to_string(), "loomfox".to_string()]).unwrap();
        cx.update(crate::tokens::theme::init);
        let (shell, cx) = cx.add_window_view(move |window, cx| crate::shell::Shell::new(Some(root), "Menlo".into(), window, cx));
        cx.run_until_parked();
        // Tall enough for the rules under the checkup.
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));
        shell.update_in(cx, |shell, window, cx| shell.open_settings_section(super::SettingsSection::Access, window, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("access-remove-program-loomfox").is_some(), "every rule is listed");
        let remove = cx.debug_bounds("access-remove-program-gh").expect("Remove");
        cx.simulate_click(remove.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        let left: Vec<String> = program_rules::rules().into_iter().map(|rule| rule.program).collect();
        assert_eq!(left, ["loomfox"]);
        assert!(cx.debug_bounds("access-remove-program-gh").is_none());
    }

    /// Settings › Company's Save: the company's name changes where the app reads it; a name
    /// another company has is refused with a reason to show.
    #[test]
    fn renaming_the_company_changes_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("loomfox");
        let companies = root.join("globes/demo/companies");
        for (id, name) in [("kitsune", "Kitsune Studio"), ("tanuki", "Tanuki Labs")] {
            std::fs::create_dir_all(companies.join(id).join("projects")).unwrap();
            std::fs::write(companies.join(id).join("company.toml"), format!("name = \"{name}\"\n")).unwrap();
        }
        std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
        let names = || {
            let mut names: Vec<String> = crate::data::load_globe(Some(root.clone()), None).into_iter().map(|company| company.name).collect();
            names.sort();
            names
        };
        assert_eq!(names(), ["Kitsune Studio", "Tanuki Labs"]);
        loomfox_core::project::rename_company(&companies.join("kitsune"), "Kitsune Films").unwrap();
        assert_eq!(names(), ["Kitsune Films", "Tanuki Labs"]);
        assert!(loomfox_core::project::rename_company(&companies.join("kitsune"), "Tanuki Labs").is_err());
        assert_eq!(names(), ["Kitsune Films", "Tanuki Labs"]);
    }

    #[test]
    fn a_name_suggests_three_letter_pairs() {
        assert_eq!(letter_suggestions("rate-rust-migration"), ["RR", "RM", "RA"]);
        assert_eq!(letter_suggestions("hyuskui"), ["HY", "HU", "HS"]);
        assert_eq!(letter_suggestions("a"), ["A"]);
        assert!(letter_suggestions("").is_empty());
    }
}
