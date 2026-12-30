//! Asking a bot to draw: the prompt box under a design's versions and on New design, with who
//! draws it (a hired bot), how many versions, which pages (This page, All N pages or chosen
//! ones) and, for a new design, its project. Sending writes the ask in the design's records and
//! sends it to the bot as your direct message, the way any DM goes
//! ([`crate::host::actions::dm_keyed`]); what came of it is read with the design
//! ([`loomfox_core::design::asking`]), so it shows the same after a restart.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use loomfox_core::design::asking::{self, State, Stop};
use loomfox_core::design::records::{self, Ask, NewAsk, Sent};
use loomfox_core::design::{self, Design};

use super::{FG, LINE, MUTED, hex, page_title, shown_page};
use crate::data::{CompanyView, DesignView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::composer::picker_pill;
use crate::shell::molecules::foxes::fox_badge;
use crate::shell::organisms::prompt_input::{PromptActions, PromptInput, prompt_input};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{PAGE_X, Page, probed_wide};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::popover::Side;

/// How many versions an ask is for until you choose.
const VERSIONS: u32 = 3;

/// The prompt box's state: what you typed and what you chose.
pub(in crate::shell) struct Asking {
    pub input: PromptInput,
    /// The bot chosen; None: [`default_bot`].
    bot: Option<String>,
    count: u32,
    scope: Scope,
    /// New design's project, by id.
    pub project: Option<String>,
    menu: Option<Menu>,
    /// The scope menu lists the pages to tick.
    choosing: bool,
    error: Option<String>,
}

/// Which of a design's pages an ask is for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) enum Scope {
    This,
    All,
    /// These, by id.
    Chosen(Vec<String>),
}

/// The box's menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) enum Menu {
    Bot,
    Count,
    Scope,
    Project,
}

impl Menu {
    fn name(self) -> &'static str {
        match self {
            Menu::Bot => "bot",
            Menu::Count => "count",
            Menu::Scope => "scope",
            Menu::Project => "project",
        }
    }
}

impl Asking {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            input: PromptInput::new(t!("ds.ask_placeholder").to_string(), cx),
            bot: None,
            count: VERSIONS,
            scope: Scope::This,
            project: None,
            menu: None,
            choosing: false,
            error: None,
        }
    }

    /// What the box shows besides its text (which redraws on its own), for a cached Design tab.
    pub fn stamp(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (&self.bot, self.count, &self.scope, &self.project, self.menu, self.choosing, &self.error).hash(hasher);
    }

    /// One of the box's menus is open (the canvas hides under it).
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Back to the defaults (the text stays), for another design.
    pub fn reset(&mut self) {
        self.bot = None;
        self.count = VERSIONS;
        self.scope = Scope::This;
        self.project = None;
        self.menu = None;
        self.choosing = false;
        self.error = None;
    }
}

/// The bots that can be asked: hired ones (a hire waiting for your OK isn't yet).
pub(in crate::shell) fn hired(company: &CompanyView) -> Vec<&FoxView> {
    company.profiles.iter().filter(|fox| !fox.pending).collect()
}

/// Who draws unless you choose: the bot last asked to draw in this company, else one whose role
/// says design, else the project's lead, else the first hired bot; never a paused one (it can't
/// start), which you can still choose and be told so.
pub(in crate::shell) fn default_bot(company: &CompanyView, project: Option<&str>) -> Option<String> {
    let hired: Vec<&FoxView> = hired(company).into_iter().filter(|fox| fox.paused_reason.is_none()).collect();
    let has = |id: &String| hired.iter().any(|fox| fox.id == *id);
    let last = company.designs.iter().flat_map(|view| view.asks.iter().map(|(ask, _)| ask)).max_by(|a, b| a.at.cmp(&b.at)).map(|ask| ask.bot.clone());
    last.filter(has)
        .or_else(|| hired.iter().find(|fox| fox.role.as_deref().is_some_and(|role| role.to_lowercase().contains("design"))).map(|fox| fox.id.clone()))
        .or_else(|| project.and_then(|id| company.projects.iter().find(|each| each.id == id)).and_then(|each| each.lead.clone()).filter(has))
        .or_else(|| hired.first().map(|fox| fox.id.clone()))
}

/// The pages `scope` names on `view`, in the design's order; `shown` is This page.
pub(in crate::shell) fn scope_pages(scope: &Scope, view: &DesignView, shown: Option<&design::Page>) -> Vec<String> {
    let pages = &view.design.pages;
    match scope {
        _ if pages.len() < 2 => pages.iter().map(|page| page.id.clone()).collect(),
        Scope::This => shown.map(|page| vec![page.id.clone()]).unwrap_or_default(),
        Scope::All => pages.iter().map(|page| page.id.clone()).collect(),
        Scope::Chosen(chosen) => pages.iter().filter(|page| chosen.contains(&page.id)).map(|page| page.id.clone()).collect(),
    }
}

/// A bot's name, else its id.
pub(in crate::shell) fn bot_name(company: &CompanyView, id: &str) -> String {
    company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string())
}

/// What an ask on a page says above its versions, and whether it offers Retry: going, waiting
/// for your OK, or fallen short ("Fern stopped with 1 of 3 versions saved."); None once done.
pub(in crate::shell) fn ask_note(company: &CompanyView, ask: &Ask, state: &State) -> Option<(String, bool)> {
    let bot = bot_name(company, &ask.bot);
    // Words about one layer: the version it changes, by its letter.
    if let Some(target) = &ask.target {
        let version = design::version_label(&target.version).unwrap_or_else(|| target.version.clone());
        return Some(match state {
            State::Sending => (t!("ds.sending", bot = bot).into(), false),
            State::Drawing { .. } => (t!("ds.changing", bot = bot, version = version).into(), false),
            State::Held => (t!("ds.held", bot = bot).into(), false),
            State::Stopped { why: Stop::Quiet, .. } => (t!("ds.change_quiet", bot = bot, version = version).into(), true),
            State::Stopped { why: Stop::SetAside, .. } => (t!("ds.set_aside", bot = bot).into(), true),
            State::Stopped { .. } => (t!("ds.change_stopped", bot = bot, version = version).into(), true),
            State::NotStarted(why) => (t!("ds.not_started", bot = bot, why = why).into(), true),
            State::Done => return None,
        });
    }
    Some(match state {
        State::Sending => (t!("ds.sending", bot = bot).into(), false),
        State::Drawing { done, wanted } => (t!("ds.drawing_so_far", bot = bot, done = done, wanted = wanted).into(), false),
        State::Held => (t!("ds.held", bot = bot).into(), false),
        // The counts are this ask's only: versions already on the page aren't among them.
        State::Stopped { done: 0, wanted: 1, why: Stop::Ended } => (t!("ds.stopped_none_one", bot = bot).into(), true),
        State::Stopped { done: 0, wanted, why: Stop::Ended } => (t!("ds.stopped_none", bot = bot, wanted = wanted).into(), true),
        State::Stopped { done, wanted, why: Stop::Ended } => (t!("ds.stopped", bot = bot, done = done, wanted = wanted).into(), true),
        State::Stopped { done: 0, wanted: 1, why: Stop::Quiet } => (t!("ds.went_quiet_none_one", bot = bot).into(), true),
        State::Stopped { done: 0, wanted, why: Stop::Quiet } => (t!("ds.went_quiet_none", bot = bot, wanted = wanted).into(), true),
        State::Stopped { done, wanted, why: Stop::Quiet } => (t!("ds.went_quiet", bot = bot, done = done, wanted = wanted).into(), true),
        State::Stopped { why: Stop::SetAside, .. } => (t!("ds.set_aside", bot = bot).into(), true),
        State::NotStarted(why) => (t!("ds.not_started", bot = bot, why = why).into(), true),
        State::Done => return None,
    })
}

/// Tests: sends an ask's message (company, bot, message) and says how it went.
#[cfg(test)]
pub(in crate::shell) type Deliver = std::rc::Rc<dyn Fn(&Path, &str, &str) -> Sent>;

thread_local! {
    /// Tests: what sending an ask does instead of waking the bot (there is no host in tests).
    #[cfg(test)]
    pub(in crate::shell) static DELIVER: std::cell::RefCell<Option<Deliver>> = Default::default();
}

/// Sends `message` to `bot` as your direct message, keeping it in the DM first, and says how it
/// went.
pub(super) fn deliver(company: &Path, bot: &str, message: &str) -> Sent {
    #[cfg(test)]
    if let Some(deliver) = DELIVER.with(|deliver| deliver.borrow().clone()) {
        return deliver(company, bot, message);
    }
    let Some(open) = loomfox_core::Company::open(company) else {
        return Sent::Failed { why: t!("ds.folder_gone").into() };
    };
    let env = crate::host::AppEnv { no_host: t!("ds.no_host").into_owned() };
    match crate::host::actions::dm_keyed(&env, &open, bot, message) {
        Err(why) | Ok((Err(why), _)) => Sent::Failed { why },
        Ok((Ok(crate::host::summon::DmStart::Run(run)), message)) => Sent::Run { run, message },
        Ok((Ok(crate::host::summon::DmStart::Held), message)) => Sent::Held { message },
    }
}

impl Shell {
    /// The prompt box: on `view` under its versions (`shown` is the page shown), or on New design
    /// (`view` None), with the line saying who gets it.
    pub(super) fn design_ask_box(&self, company: &CompanyView, view: Option<&DesignView>, shown: Option<&design::Page>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ask = &self.ds.ask;
        let project = match view {
            Some(view) => Some(view.design.project.clone()),
            None => ask.project.clone(),
        };
        let bot = ask.bot.clone().filter(|id| hired(company).iter().any(|fox| fox.id == *id)).or_else(|| default_bot(company, project.as_deref()));
        let mut pickers: Vec<AnyElement> = Vec::new();
        if view.is_none() {
            let visible: Vec<_> = company.projects.iter().filter(|each| !each.hidden).collect();
            if !visible.is_empty() {
                let name = project.as_deref().and_then(|id| visible.iter().find(|each| each.id == id)).map(|each| each.name.clone()).unwrap_or_else(|| t!("ds.pick_project_chip").into());
                let mut menu = self.ask_menu(Menu::Project, None, name, theme, cx);
                for each in visible {
                    let id = each.id.clone();
                    menu = menu.item(MenuItem::new(each.name.clone()).radio(project.as_deref() == Some(each.id.as_str())).on_select(cx.listener(move |this, _, _, cx| {
                        this.ds.ask.project = Some(id.clone());
                        this.ds.ask.menu = None;
                        this.ds.ask.error = None;
                        cx.notify();
                    })));
                }
                pickers.push(probed("ds-project", menu.into_any_element()));
            }
        }
        let pages = view.map(|view| view.design.pages.len()).unwrap_or(1);
        if let Some(view) = view.filter(|_| pages > 1) {
            let value = match &ask.scope {
                Scope::This => t!("ds.this_page").to_string(),
                Scope::All => t!("ds.all_pages", count = pages).to_string(),
                Scope::Chosen(_) => crate::i18n::count(scope_pages(&ask.scope, view, shown).len(), "ds.pages"),
            };
            let mut menu = self.ask_menu(Menu::Scope, None, value, theme, cx);
            let here = shown.map(|page| page.name.clone()).unwrap_or_default();
            menu = menu
                .item(MenuItem::new(t!("ds.this_page_named", page = here).to_string()).radio(ask.scope == Scope::This).on_select(cx.listener(|this, _, _, cx| this.ds_scope(Scope::This, cx))))
                .item(MenuItem::new(t!("ds.all_pages", count = pages).to_string()).radio(ask.scope == Scope::All).on_select(cx.listener(|this, _, _, cx| this.ds_scope(Scope::All, cx))));
            let shown_id = shown.map(|page| page.id.clone());
            menu = menu.item(MenuItem::new(t!("ds.choose_pages").to_string()).radio(matches!(ask.scope, Scope::Chosen(_))).close_on_select(false).on_select(cx.listener(move |this, _, _, cx| {
                if !matches!(this.ds.ask.scope, Scope::Chosen(_)) {
                    this.ds.ask.scope = Scope::Chosen(shown_id.clone().into_iter().collect());
                }
                this.ds.ask.choosing = true;
                cx.notify();
            })));
            if let Scope::Chosen(chosen) = &ask.scope
                && ask.choosing
            {
                menu = menu.separator();
                for page in &view.design.pages {
                    let id = page.id.clone();
                    menu = menu.item(MenuItem::new(page.name.clone()).checked(chosen.contains(&page.id)).on_select(cx.listener(move |this, _, _, cx| {
                        if let Scope::Chosen(chosen) = &mut this.ds.ask.scope {
                            match chosen.iter().position(|each| *each == id) {
                                // One page stays ticked: an ask is for at least one.
                                Some(at) if chosen.len() > 1 => {
                                    chosen.remove(at);
                                },
                                Some(_) => {},
                                None => chosen.push(id.clone()),
                            }
                        }
                        cx.notify();
                    })));
                }
            }
            pickers.push(probed("ds-scope", menu.into_any_element()));
        }
        let mut menu = self.ask_menu(Menu::Count, None, crate::i18n::count(ask.count as usize, "ds.versions"), theme, cx);
        for count in 1..=records::MOST_VERSIONS {
            menu = menu.item(MenuItem::new(crate::i18n::count(count as usize, "ds.versions")).radio(ask.count == count).on_select(cx.listener(move |this, _, _, cx| {
                this.ds.ask.count = count;
                this.ds.ask.menu = None;
                cx.notify();
            })));
        }
        pickers.push(probed("ds-count", menu.into_any_element()));
        if let Some(bot) = &bot {
            let fox = company.profile(bot);
            let name = bot_name(company, bot);
            let face = fox_badge(&name, fox.and_then(|fox| fox.portrait.as_ref()), 18.0);
            let mut menu = self.ask_menu(Menu::Bot, Some(face), name, theme, cx);
            for each in hired(company) {
                let id = each.id.clone();
                menu = menu.item(
                    MenuItem::new(each.name.clone())
                        .icon(fox_badge(&each.name, each.portrait.as_ref(), 16.0))
                        .radio(*bot == each.id)
                        .on_select(cx.listener(move |this, _, _, cx| {
                            this.ds.ask.bot = Some(id.clone());
                            this.ds.ask.menu = None;
                            cx.notify();
                        })),
                );
            }
            pickers.push(probed("ds-bot", menu.into_any_element()));
        }

        let this = cx.entity().downgrade();
        let send = this.clone();
        let actions = PromptActions {
            attach: None,
            remove: std::rc::Rc::new(|_, _, _| {}),
            send: std::rc::Rc::new(move |window, cx| {
                let _ = send.update(cx, |this, cx| this.ds_send(window, cx));
            }),
            pickers,
            add: None,
            menu: None,
            note: None,
        };
        let line = match (&ask.error, &bot) {
            (Some(error), _) => probed_wide("ds-ask-error", div().w_full().text_size(px(13.0)).text_color(theme.destructive).child(error.clone())),
            (None, None) => probed_wide("ds-ask-line", div().w_full().text_size(px(13.0)).text_color(hex(MUTED)).child(t!("ds.no_bots").to_string())),
            (None, Some(_)) if view.is_none() && company.projects.iter().all(|each| each.hidden) => {
                probed_wide("ds-ask-line", div().w_full().text_size(px(13.0)).text_color(hex(MUTED)).child(t!("ds.no_projects").to_string()))
            },
            (None, Some(bot)) => {
                let asked = view.map(|view| scope_pages(&ask.scope, view, shown).len()).unwrap_or(1);
                let versions = crate::i18n::count(ask.count as usize, "ds.versions");
                let line = if asked > 1 {
                    t!("ds.ask_line_pages", bot = bot_name(company, bot), versions = versions, pages = asked).to_string()
                } else {
                    t!("ds.ask_line", bot = bot_name(company, bot), versions = versions).to_string()
                };
                probed_wide("ds-ask-line", div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(MUTED)).child(line))
            },
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(probed_box(prompt_input("ds", &ask.input, None, actions, theme, cx)))
            .child(line)
            .into_any_element()
    }

    /// One of the box's pills and its menu, opening above it.
    fn ask_menu(&self, which: Menu, lead: Option<AnyElement>, value: String, theme: &Theme, cx: &mut Context<Self>) -> DropdownMenu {
        let open = self.ds.ask.menu == Some(which);
        let name = which.name();
        let pill = picker_pill(format!("ds-{name}-pill"), lead, None, value, theme);
        DropdownMenu::new(SharedString::from(format!("ds-{name}-menu")), open).side(Side::Top).width(px(220.0)).trigger(pill).on_open_change(cx.listener(
            move |this, open: &bool, _, cx| {
                this.ds.ask.menu = open.then_some(which);
                if !*open {
                    this.ds.ask.choosing = false;
                }
                cx.notify();
            },
        ))
    }

    pub(in crate::shell) fn ds_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.ds.ask.scope = scope;
        self.ds.ask.choosing = false;
        self.ds.ask.menu = None;
        cx.notify();
    }

    /// Opens the box's menu named `name` (scope, count, bot or project): for screenshots and
    /// tests.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn ds_open_menu(&mut self, name: &str, cx: &mut Context<Self>) {
        self.ds.ask.menu = [Menu::Bot, Menu::Count, Menu::Scope, Menu::Project].into_iter().find(|menu| menu.name() == name);
        cx.notify();
    }

    /// Types `text` into the box: for screenshots and tests.
    #[cfg_attr(not(any(test, feature = "screenshot")), allow(dead_code))]
    pub(in crate::shell) fn ds_compose(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ds.ask.input.text.update(cx, |input, cx| input.set_text(text.to_string(), window, cx));
    }

    /// Sends what the box says: on New design, the design is made first (untitled, for the bot
    /// to name) and opened.
    pub(in crate::shell) fn ds_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let text = self.ds.ask.input.text.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let shown = self.shown_design_id(cx);
        let new = shown.is_none() && self.mode == crate::shell::COMPANIES_MODE && self.co.page == Page::NewDesign;
        let project = match &shown {
            Some(id) => company.designs.iter().find(|view| view.design.id == *id).map(|view| view.design.project.clone()),
            None => self.ds.ask.project.clone().filter(|id| company.projects.iter().any(|each| each.id == *id && !each.hidden)),
        };
        let bot = self.ds.ask.bot.clone().filter(|id| hired(company).iter().any(|fox| fox.id == *id)).or_else(|| default_bot(company, project.as_deref()));
        let Some(bot) = bot else {
            self.ds.ask.error = Some(t!("ds.no_bots").into());
            cx.notify();
            return;
        };
        let (made, pages) = if new {
            let Some(project) = project else {
                self.ds.ask.error = Some(t!("ds.pick_project").into());
                cx.notify();
                return;
            };
            let new = design::NewDesign { name: design::UNTITLED.into(), project, created_from: None, first_page: None };
            match design::create(&path, new) {
                Ok(made) => {
                    let pages = made.pages.iter().map(|page| page.id.clone()).take(1).collect();
                    (made, pages)
                },
                Err(error) => {
                    self.ds.ask.error = Some(error);
                    cx.notify();
                    return;
                },
            }
        } else {
            let Some(id) = &shown else { return };
            let Some(view) = company.designs.iter().find(|view| view.design.id == *id) else { return };
            let shown = shown_page(view, self.ds.page.as_deref());
            (view.design.clone(), scope_pages(&self.ds.ask.scope, view, shown))
        };
        let asked = records::ask(&path, &made, NewAsk { bot, text, pages, count: self.ds.ask.count, target: None });
        self.ds.ask.menu = None;
        self.ds.ask.error = None;
        match asked {
            Ok(ask) => {
                self.ds.ask.input.text.update(cx, |input, cx| input.set_text("", window, cx));
                self.send_ask(path, made.clone(), ask, cx);
            },
            Err(error) => self.ds.ask.error = Some(error),
        }
        if new {
            self.ds.page = None;
            let id = made.id;
            self.reload_then(cx, move |this, _, cx| this.go(Page::Design(id), cx));
        } else {
            self.reload(cx);
        }
        cx.notify();
    }

    /// Asks again for what ask `ask` on design `id` is missing: the same words, to the same bot,
    /// one ask for each shortfall (pages missing the same number of versions go together).
    pub(in crate::shell) fn ds_retry(&mut self, id: &str, ask: &str, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let Some(view) = company.designs.iter().find(|view| view.design.id == id) else { return };
        let Some((old, _)) = view.asks.iter().find(|(each, _)| each.id == ask) else { return };
        let short: Vec<(String, u32)> = old
            .pages
            .iter()
            .map(|asked| (asked.page.clone(), old.count - asking::came(&view.design, old, &asked.page) as u32))
            .filter(|(page, missing)| *missing > 0 && view.design.page(page).is_some())
            .collect();
        let mut counts: Vec<u32> = short.iter().map(|(_, missing)| *missing).collect();
        counts.sort_unstable();
        counts.dedup();
        let (bot, text, made) = (old.bot.clone(), old.text.clone(), view.design.clone());
        // Words about one layer are asked again about the same layer, as the version is now.
        let target = old.target.as_ref().map(|target| (target.version.clone(), target.layer.clone()));
        for count in counts {
            let pages = short.iter().filter(|(_, missing)| *missing == count).map(|(page, _)| page.clone()).collect();
            match records::ask(&path, &made, NewAsk { bot: bot.clone(), text: text.clone(), pages, count, target: target.clone() }) {
                Ok(ask) => self.send_ask(path.clone(), made.clone(), ask, cx),
                Err(error) => self.ds.ask.error = Some(error),
            }
        }
        self.reload(cx);
        cx.notify();
    }

    /// Sends `ask` off the UI thread (starting a bot takes seconds) and records how it went.
    pub(super) fn send_ask(&mut self, company: PathBuf, made: Design, ask: Ask, cx: &mut Context<Self>) {
        let message = design::ask_message(&made, &ask);
        let job = cx.background_executor().spawn(async move {
            let sent = deliver(&company, &ask.bot, &message);
            records::sent(&company, &made, &ask.id, sent)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.ds.ask.error = Some(error);
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// New design: the question, the prompt box with the project, and nothing else until sent.
    pub(in crate::shell) fn new_design_page(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let back = super::back_link(cx);
        let header = div()
            .flex_none()
            .px(px(PAGE_X))
            .pt(px(14.0))
            .pb(px(14.0))
            .border_b_1()
            .border_color(hex(LINE))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().flex().child(back))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(probed("ds-name", div().text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(design::UNTITLED.to_string())))
                    .child(div().text_size(px(13.0)).text_color(hex(MUTED)).child(t!("ds.named_later").to_string())),
            );
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div().flex_1().min_h_0().flex().justify_center().pt(px(96.0)).px(px(PAGE_X)).child(
                    div()
                        .w_full()
                        .max_w(px(680.0))
                        .flex()
                        .flex_col()
                        .gap(px(20.0))
                        .child(probed("ds-ask-title", page_title(t!("ds.what_to_design").into())))
                        .child(self.design_ask_box(company, None, None, theme, cx)),
                ),
            )
            .into_any_element()
    }
}

/// The box, probed as a whole for tests and screenshots.
fn probed_box(element: AnyElement) -> AnyElement {
    probed("ds-ask", div().w_full().child(element))
}

/// Retry, under an ask that fell short.
pub(super) fn retry_button(id: String, ask: String, cx: &mut Context<Shell>) -> AnyElement {
    probed(
        "ds-retry",
        Button::new("ds-retry", t!("ds.retry").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| this.ds_retry(&id, &ask, cx))),
    )
}
