//! Asking bots to draw: the prompt box on New design, with its project and how many frames.
//! Only the bots the words @-name are asked, each for that many frames; words that name nobody
//! make the design with them as your own note on its page, sent to no bot. Sending writes each
//! ask in the design's records and sends it to its bot as your direct message, the way any DM
//! goes ([`crate::host::actions::dm_keyed`]); what came of it is read with the design
//! ([`loomfox_core::design::asking`]), so it shows the same after a restart.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, FontWeight, SharedString, Subscription, Window, div, prelude::*, px};
use loomfox_core::design::asking::{self, State, Stop};
use loomfox_core::design::records::{self, Ask, NewAsk, NewComment, Sent};
use loomfox_core::design::{self, Author, Design};

use super::comments::{MentionBox, named_bots, who_answers};
use super::{FG, LINE, MUTED, hex, page_title};
use crate::data::{CompanyView, FoxView};
use crate::shell::Shell;
use crate::shell::molecules::composer::picker_pill;
use crate::shell::organisms::prompt_input::{PromptActions, PromptInput, prompt_input};
use crate::shell::pages::channels::trailing_mention;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::{PAGE_X, Page, probed_wide};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::InputEvent;
use crate::ui::popover::Side;

/// How many frames each bot is asked for until you choose.
const FRAMES: u32 = 3;

/// The prompt box's state: what you typed and what you chose.
pub(in crate::shell) struct Asking {
    pub input: PromptInput,
    count: u32,
    /// New design's project, by id.
    pub project: Option<String>,
    menu: Option<Menu>,
    error: Option<String>,
    /// The @word being typed at the end of the box, if one is (the @ picker is the page's).
    pub mention: Option<String>,
    _typed: Subscription,
}

/// The box's menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) enum Menu {
    Count,
    Project,
}

impl Menu {
    fn name(self) -> &'static str {
        match self {
            Menu::Count => "count",
            Menu::Project => "project",
        }
    }
}

impl Asking {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let input = PromptInput::new(t!("ds.ask_placeholder").to_string(), cx);
        let typed = cx.subscribe(&input.text, |this: &mut Shell, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change(_)) {
                return;
            }
            let mention = trailing_mention(&input.read(cx).text()).map(|(_, word)| word.to_string());
            if mention != this.ds.ask.mention {
                this.ds.ask.mention = mention;
                this.ds.comment.pick = 0;
                cx.notify();
            }
        });
        Self { input, count: FRAMES, project: None, menu: None, error: None, mention: None, _typed: typed }
    }

    /// What the box shows besides its text (which redraws on its own), for a cached Design tab.
    pub fn stamp(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (self.count, &self.project, self.menu, &self.error, &self.mention).hash(hasher);
    }

    /// One of the box's menus is open (the canvas hides under it).
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Back to the defaults (the text stays), for another design.
    pub fn reset(&mut self) {
        self.count = FRAMES;
        self.project = None;
        self.menu = None;
        self.error = None;
    }
}

/// The bots that can be asked: hired ones (a hire waiting for your OK isn't yet).
pub(in crate::shell) fn hired(company: &CompanyView) -> Vec<&FoxView> {
    company.profiles.iter().filter(|fox| !fox.pending).collect()
}

/// A bot's name, else its id.
pub(in crate::shell) fn bot_name(company: &CompanyView, id: &str) -> String {
    company.profile(id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string())
}

/// What an ask on a page says above its frames, and whether it offers Ask again: going,
/// waiting for your OK, or fallen short ("Fern stopped with 1 of 3 frames saved."); None once
/// done.
pub(in crate::shell) fn ask_note(company: &CompanyView, ask: &Ask, state: &State) -> Option<(String, bool)> {
    let bot = bot_name(company, &ask.bot);
    Some(match state {
        State::Sending => (t!("ds.sending", bot = bot).into(), false),
        State::Drawing { done, wanted } => (t!("ds.drawing_so_far", bot = bot, done = done, wanted = wanted).into(), false),
        State::Held => (t!("ds.held", bot = bot).into(), false),
        // The counts are this ask's only: frames already on the page aren't among them.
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
    /// New design's prompt box: its project and how many frames, the @ picker while an @word
    /// is typed, and the line saying who gets it.
    pub(super) fn design_ask_box(&self, company: &CompanyView, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ask = &self.ds.ask;
        let project = ask.project.clone();
        let mut pickers: Vec<AnyElement> = Vec::new();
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
        let mut menu = self.ask_menu(Menu::Count, None, crate::i18n::count(ask.count as usize, "ds.frames"), theme, cx);
        for count in 1..=records::MOST_VERSIONS {
            menu = menu.item(MenuItem::new(crate::i18n::count(count as usize, "ds.frames")).radio(ask.count == count).on_select(cx.listener(move |this, _, _, cx| {
                this.ds.ask.count = count;
                this.ds.ask.menu = None;
                cx.notify();
            })));
        }
        pickers.push(probed("ds-count", menu.into_any_element()));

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
        let text = ask.input.text.read(cx).text().to_string();
        let named = named_bots(company, &text);
        let muted = |line: String| probed_wide("ds-ask-line", div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(MUTED)).child(line));
        let line = match &ask.error {
            Some(error) => probed_wide("ds-ask-error", div().w_full().text_size(px(13.0)).text_color(theme.destructive).child(error.clone())),
            None if company.projects.iter().all(|each| each.hidden) => muted(t!("ds.no_projects").to_string()),
            None if named.is_empty() => muted(who_answers(company, &named)),
            None => muted(t!("ds.ask_line", bots = names(company, &named), frames = crate::i18n::count(ask.count as usize, "ds.frames")).to_string()),
        };
        let (picker, choices) = self.mention_picker(company, &text, MentionBox::Ask, theme, cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(picker)
            .capture_key_down(self.mention_keys(choices, ask.input.text.clone(), MentionBox::Ask, cx))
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
                cx.notify();
            },
        ))
    }

    /// Opens the box's menu named `name` (count or project): for screenshots and tests.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn ds_open_menu(&mut self, name: &str, cx: &mut Context<Self>) {
        self.ds.ask.menu = [Menu::Count, Menu::Project].into_iter().find(|menu| menu.name() == name);
        cx.notify();
    }

    /// Types `text` into the box: for screenshots and tests.
    #[cfg_attr(not(any(test, feature = "screenshot")), allow(dead_code))]
    pub(in crate::shell) fn ds_compose(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ds.ask.input.text.update(cx, |input, cx| input.set_text(text.to_string(), window, cx));
    }

    /// Sends what New design's box says: the design is made (untitled, for a bot to name) and
    /// opened, and each bot the words @-name is asked for its frames. Words that name nobody stay
    /// on its page as your note, and no bot is woken.
    pub(in crate::shell) fn ds_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !(self.mode == crate::shell::COMPANIES_MODE && self.co.page == Page::NewDesign) {
            return;
        }
        let Some(company) = self.current_company() else { return };
        let path = company.path.clone();
        let text = self.ds.ask.input.text.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(project) = self.ds.ask.project.clone().filter(|id| company.projects.iter().any(|each| each.id == *id && !each.hidden)) else {
            self.ds.ask.error = Some(t!("ds.pick_project").into());
            cx.notify();
            return;
        };
        let named = named_bots(company, &text);
        let new = design::NewDesign { name: design::UNTITLED.into(), project, created_from: None, first_page: None };
        let made = match design::create(&path, new) {
            Ok(made) => made,
            Err(error) => {
                self.ds.ask.error = Some(error);
                cx.notify();
                return;
            },
        };
        let pages: Vec<String> = made.pages.iter().map(|page| page.id.clone()).take(1).collect();
        self.ds.ask.menu = None;
        self.ds.ask.error = None;
        self.ds.ask.input.text.update(cx, |input, cx| input.set_text("", window, cx));
        if named.is_empty() {
            let note = NewComment { page: pages.first().cloned().unwrap_or_default(), version: String::new(), anchor: None, author: Author::Person(loomfox_core::fox::GOD.into()), text: text.clone(), to: Vec::new() };
            if let Err(error) = records::comment(&path, &made, note) {
                self.ds.ask.error = Some(error);
            }
        }
        for bot in named {
            match records::ask(&path, &made, NewAsk { bot, text: text.clone(), pages: pages.clone(), count: self.ds.ask.count, based_on: None }) {
                Ok(ask) => self.send_ask(path.clone(), made.clone(), ask, cx),
                Err(error) => self.ds.ask.error = Some(error),
            }
        }
        self.ds.page = None;
        let id = made.id;
        self.reload_then(cx, move |this, _, cx| this.go(Page::Design(id), cx));
        cx.notify();
    }

    /// Asks again for what ask `ask` on design `id` is missing: the same words, to the same bot,
    /// one ask for each shortfall (pages missing the same number of frames go together).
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
        // Words about one layer are asked again about the same layer of the same frame.
        let based_on = old.based_on.as_ref().map(|from| (from.version.clone(), from.layer.clone()));
        for count in counts {
            let pages = short.iter().filter(|(_, missing)| *missing == count).map(|(page, _)| page.clone()).collect();
            match records::ask(&path, &made, NewAsk { bot: bot.clone(), text: text.clone(), pages, count, based_on: based_on.clone() }) {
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
                        .child(self.design_ask_box(company, theme, cx)),
                ),
            )
            .into_any_element()
    }
}

/// The box, probed as a whole for tests and screenshots.
fn probed_box(element: AnyElement) -> AnyElement {
    probed("ds-ask", div().w_full().child(element))
}

/// Ask again, under an ask that fell short.
pub(super) fn retry_button(id: String, ask: String, cx: &mut Context<Shell>) -> AnyElement {
    probed(
        "ds-retry",
        Button::new("ds-retry", t!("ds.retry").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| this.ds_retry(&id, &ask, cx))),
    )
}

/// "Iris", "Iris and Maya": the bots `ids`, by name.
fn names(company: &CompanyView, ids: &[String]) -> String {
    let names: Vec<String> = ids.iter().map(|id| bot_name(company, id)).collect();
    match names.as_slice() {
        [one] => one.clone(),
        [rest @ .., last] => t!("common.and_list", rest = rest.join(", "), last = last).into_owned(),
        [] => String::new(),
    }
}
