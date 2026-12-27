//! Adding sub-tasks inline (board tdc-subtasks-adding): no dialog. A focused input; Enter adds
//! what it holds as a row right away and keeps a fresh input open, Esc ends. On its right the
//! assignee pick (the parent's assignee to start) and the agent pick (that bot's agent); Tab or
//! a click opens the assignee menu: the company's bots with faces and roles, then You (a plain
//! to-do, no agent). Picking a bot whose agent differs switches the agent pick to theirs.
//!
//! The row only collects; whoever shows it makes the task ([`AddEvent::Add`]).

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, Subscription, Window, div,
    prelude::*, px, rgb,
};

use crate::shell::atoms::logos::agent_mark;
use crate::shell::molecules::foxes::{fox_avatar, you_avatar};
use crate::shell::pages::onboarding::probed;
use crate::tokens::icons::{CHEVRON_DOWN, icon};
use crate::tokens::theme::ActiveTheme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::popover::{Align, Side};

/// A bot the assignee menu offers, with the agent its tasks start with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct BotChoice {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    pub portrait: Option<PathBuf>,
    /// The agent's catalog id and its name ("claude", "Claude Code").
    pub agent: (String, String),
}

/// Who a new sub-task goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Pick {
    Bot(String),
    /// You: a plain to-do, no agent.
    You,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum AddEvent {
    /// Make this sub-task: its title, its bot (None: you) and agent.
    Add { title: String, fox: Option<String>, agent: Option<String> },
    /// Esc: done adding.
    Done,
}

pub(in crate::shell) struct SubtaskAdd {
    input: Entity<TextInput>,
    _events: Subscription,
    bots: Vec<BotChoice>,
    pick: Pick,
    /// The agents to pick from: (id, name).
    agents: Vec<(String, String)>,
    /// The agent picked by hand; None: the picked bot's.
    agent: Option<String>,
    pub bot_menu: bool,
    pub agent_menu: bool,
    /// Whether the row sits too low in the window for its menus to open below it; set each
    /// paint from where the row was laid out.
    low: Rc<Cell<bool>>,
}

/// About the bot menu's height (four bots, a separator and You) plus its gap.
const MENU_ROOM: f32 = 300.0;

/// The side a menu opens on: above the row when there isn't room for it below.
fn menu_side(row_bottom: f32, window_h: f32) -> Side {
    if row_bottom + MENU_ROOM > window_h && row_bottom > MENU_ROOM { Side::Top } else { Side::Bottom }
}

impl EventEmitter<AddEvent> for SubtaskAdd {}

impl SubtaskAdd {
    /// `pick`: the parent's assignee to start with.
    pub fn new(bots: Vec<BotChoice>, agents: Vec<(String, String)>, pick: Pick, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).bare().placeholder("What the sub-task is"));
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Submit(text) => this.submit(text, window, cx),
            InputEvent::Change(_) => cx.notify(),
        });
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        Self { input, _events: events, bots, pick, agents, agent: None, bot_menu: false, agent_menu: false, low: Rc::default() }
    }

    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// The bot picked, if it is one.
    fn bot(&self) -> Option<&BotChoice> {
        match &self.pick {
            Pick::Bot(id) => self.bots.iter().find(|bot| &bot.id == id),
            Pick::You => None,
        }
    }

    /// The agent the sub-task gets: the one picked by hand, else its bot's; none for you.
    pub fn agent(&self) -> Option<(String, String)> {
        let bot = self.bot()?;
        let id = self.agent.clone().unwrap_or_else(|| bot.agent.0.clone());
        let name = self.agents.iter().find(|(each, _)| *each == id).map(|(_, name)| name.clone()).unwrap_or_else(|| {
            if id == bot.agent.0 { bot.agent.1.clone() } else { id.clone() }
        });
        Some((id, name))
    }

    pub fn set_pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        // Another bot: its own agent, unless one was picked by hand for the same agent.
        self.agent = None;
        self.pick = pick;
        self.bot_menu = false;
        cx.notify();
    }

    fn submit(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = text.trim().to_string();
        if title.is_empty() {
            return;
        }
        let fox = match &self.pick {
            Pick::Bot(id) => Some(id.clone()),
            Pick::You => None,
        };
        let agent = self.agent().map(|(id, _)| id);
        cx.emit(AddEvent::Add { title, fox, agent });
        // A fresh input for the next one, still focused.
        self.input.update(cx, |input, cx| input.set_text("", window, cx));
        cx.notify();
    }

    /// Esc ends (a menu open closes first); Tab opens the assignee menu. Mid-composition keys
    /// belong to the IME.
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() || event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.bot_menu || self.agent_menu {
                    self.bot_menu = false;
                    self.agent_menu = false;
                } else {
                    cx.emit(AddEvent::Done);
                }
            },
            "tab" => {
                self.agent_menu = false;
                self.bot_menu = !self.bot_menu;
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for SubtaskAdd {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

/// A pill on the input's right: a face or mark, a name, and a chevron.
fn pick_pill(id: &'static str, open: bool, lead: AnyElement, name: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(28.0))
        .pl(px(6.0))
        .pr(px(8.0))
        .rounded_full()
        .border_1()
        .border_color(if open { rgb(0x3a3a3d) } else { rgb(0x2A2A2D) })
        .bg(if open { rgb(0x1E1E21) } else { rgb(0x0B0B0C) })
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xE8E7EA))
        .whitespace_nowrap()
        .cursor_pointer()
        .child(lead)
        .child(name)
        .child(icon(CHEVRON_DOWN).size(px(12.0)).text_color(rgb(0x8E8D91)))
}

/// A menu row's lead: a face, a name and a muted role.
fn person(face: AnyElement, name: &str, note: Option<&str>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(face)
        .child(div().font_weight(FontWeight::MEDIUM).child(name.to_string()))
        .children(note.map(|note| div().text_size(px(12.0)).text_color(rgb(0x8E8D91)).child(note.to_string())))
        .into_any_element()
}

/// One key and what it does, for the hint line under the input.
fn hint(key: &'static str, does: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .child(
            div()
                .mr(px(5.0))
                .px(px(5.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(rgb(0x3a3a3d))
                .text_size(px(11.0))
                .text_color(rgb(0xAAA9AD))
                .child(key),
        )
        .child(does)
        .into_any_element()
}

impl Render for SubtaskAdd {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("SubtaskAdd");
        let theme = cx.theme().clone();
        let you_face = you_avatar(18.0, &theme);
        let (who_face, who_name) = match self.bot() {
            Some(bot) => (fox_avatar(&bot.name, bot.portrait.as_ref(), 18.0), bot.name.clone()),
            None => (you_avatar(18.0, &theme), "You".to_string()),
        };
        let side = if self.low.get() { Side::Top } else { Side::Bottom };
        let low = self.low.clone();
        let mut bots = DropdownMenu::new("tp-sub-who-menu", self.bot_menu)
            .side(side)
            .align(Align::End)
            .width(px(232.0))
            .trigger(probed("tp-sub-who", pick_pill("tp-sub-who", self.bot_menu, who_face, who_name)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.bot_menu = *open;
                this.agent_menu = false;
                cx.notify();
            }));
        for bot in &self.bots {
            let id = bot.id.clone();
            bots = bots.item(
                MenuItem::new("")
                    .icon(person(fox_avatar(&bot.name, bot.portrait.as_ref(), 18.0), &bot.name, bot.role.as_deref()))
                    .checked(self.pick == Pick::Bot(bot.id.clone()))
                    .close_on_select(true)
                    .on_select(cx.listener(move |this, _, window, cx| {
                        this.set_pick(Pick::Bot(id.clone()), cx);
                        let handle = this.input.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    })),
            );
        }
        bots = bots.separator().item(
            MenuItem::new("")
                .icon(person(you_face, "You", Some("no agent, a to-do for you")))
                .checked(self.pick == Pick::You)
                .close_on_select(true)
                .on_select(cx.listener(|this, _, window, cx| {
                    this.set_pick(Pick::You, cx);
                    let handle = this.input.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                })),
        );
        // The agent pick: only for a bot.
        let agent = self.agent().map(|(id, name)| {
            let mut menu = DropdownMenu::new("tp-sub-agent-menu", self.agent_menu)
                .side(side)
                .align(Align::End)
                .width(px(200.0))
                .trigger(probed("tp-sub-agent", pick_pill("tp-sub-agent", self.agent_menu, agent_mark(&id, &name, 14.0).into_any_element(), name.clone())))
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.agent_menu = *open;
                    this.bot_menu = false;
                    cx.notify();
                }));
            for (each, each_name) in &self.agents {
                let pick = each.clone();
                menu = menu.item(
                    MenuItem::new(each_name.clone())
                        .icon(agent_mark(each, each_name, 16.0))
                        .checked(*each == id)
                        .close_on_select(true)
                        .on_select(cx.listener(move |this, _, _, cx| {
                            this.agent = Some(pick.clone());
                            this.agent_menu = false;
                            cx.notify();
                        })),
                );
            }
            menu
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_h(px(40.0))
                    .pl(px(12.0))
                    .pr(px(6.0))
                    .py(px(4.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(rgb(0x3a3a3d))
                    .bg(rgb(0x141416))
                    .on_children_prepainted(move |bounds, window, _| {
                        if let Some(bottom) = bounds.iter().map(|b| f32::from(b.bottom())).reduce(f32::max) {
                            low.set(menu_side(bottom, f32::from(window.viewport_size().height)) == Side::Top);
                        }
                    })
                    .text_size(px(13.5))
                    .text_color(rgb(0xF6F5F4))
                    .child(div().flex_1().min_w_0().child(probed("tp-sub-title", self.input.clone())))
                    .child(bots)
                    .children(agent),
            )
            .child(
                div()
                    .flex()
                    // A narrow column wraps the hints instead of running them under the panel.
                    .flex_wrap()
                    .gap(px(14.0))
                    .pl(px(12.0))
                    .text_size(px(12.0))
                    .text_color(rgb(0x8E8D91))
                    .child(hint("Enter", "add, next one"))
                    .child(hint("Tab", "assignee"))
                    .child(hint("Esc", "done adding")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menus_open_above_a_row_near_the_windows_bottom() {
        // 1000x944 window, the row low in the panel: above.
        assert!(menu_side(880.0, 944.0) == Side::Top);
        // High on the page: below.
        assert!(menu_side(400.0, 944.0) == Side::Bottom);
        // A window too short for either side: below, where the window keeps it in.
        assert!(menu_side(200.0, 260.0) == Side::Bottom);
    }
    use gpui::TestAppContext;

    fn bots() -> Vec<BotChoice> {
        let bot = |id: &str, name: &str, role: &str, agent: (&str, &str)| BotChoice {
            id: id.into(),
            name: name.into(),
            role: Some(role.into()),
            portrait: None,
            agent: (agent.0.into(), agent.1.into()),
        };
        vec![
            bot("nadia", "Nadia", "PR Reviewer", ("claude", "Claude Code")),
            bot("theo", "Theo", "Contribution Engineer", ("codex", "Codex")),
        ]
    }

    struct Host {
        add: Entity<SubtaskAdd>,
        heard: Vec<AddEvent>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(20.0)).child(self.add.clone())
        }
    }

    fn host(cx: &mut TestAppContext) -> (Entity<Host>, &mut gpui::VisualTestContext) {
        cx.update(crate::tokens::theme::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let agents = vec![("claude".to_string(), "Claude Code".to_string()), ("codex".to_string(), "Codex".to_string())];
            let add = cx.new(|cx| SubtaskAdd::new(bots(), agents, Pick::Bot("nadia".into()), window, cx));
            cx.subscribe(&add, |host: &mut Host, _, event: &AddEvent, _| host.heard.push(event.clone())).detach();
            Host { add, heard: Vec::new() }
        });
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui::test]
    fn enter_adds_and_keeps_a_fresh_input_open_and_esc_ends(cx: &mut TestAppContext) {
        let (view, cx) = host(cx);
        let add = view.read_with(cx, |host, _| host.add.clone());
        cx.simulate_input("Read CONTRIBUTING.md");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("List what reviewers asked for most");
        cx.simulate_keystrokes("enter");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let heard = view.read_with(cx, |host, _| host.heard.clone());
        assert_eq!(
            heard,
            vec![
                AddEvent::Add { title: "Read CONTRIBUTING.md".into(), fox: Some("nadia".into()), agent: Some("claude".into()) },
                AddEvent::Add { title: "List what reviewers asked for most".into(), fox: Some("nadia".into()), agent: Some("claude".into()) },
            ],
            "an empty Enter adds nothing"
        );
        assert_eq!(add.read_with(cx, |add, cx| add.input.read(cx).text()), "", "a fresh input");
        assert!(cx.update(|window, cx| add.read(cx).input.read(cx).is_focused(window)), "still focused for the next one");
        cx.simulate_keystrokes("escape");
        assert_eq!(view.read_with(cx, |host, _| host.heard.last().cloned()), Some(AddEvent::Done));
    }

    #[gpui::test]
    fn tab_opens_the_assignee_menu_and_a_bot_brings_its_own_agent(cx: &mut TestAppContext) {
        let (view, cx) = host(cx);
        let add = view.read_with(cx, |host, _| host.add.clone());
        cx.simulate_keystrokes("tab");
        assert!(add.read_with(cx, |add, _| add.bot_menu), "Tab opens the assignee menu, not the next field");
        cx.simulate_keystrokes("escape");
        assert!(add.read_with(cx, |add, _| !add.bot_menu), "Esc closes the menu first");
        assert!(view.read_with(cx, |host, _| host.heard.is_empty()), "and doesn't end adding");
        add.update(cx, |add, cx| add.set_pick(Pick::Bot("theo".into()), cx));
        assert_eq!(add.read_with(cx, |add, _| add.agent()), Some(("codex".into(), "Codex".into())), "Theo's agent");
        add.update(cx, |add, cx| add.set_pick(Pick::You, cx));
        assert_eq!(add.read_with(cx, |add, _| add.agent()), None, "you: a plain to-do, no agent");
        cx.simulate_input("Check the wording");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            view.read_with(cx, |host, _| host.heard.last().cloned()),
            Some(AddEvent::Add { title: "Check the wording".into(), fox: None, agent: None })
        );
    }

    #[gpui::test]
    fn enter_mid_composition_belongs_to_the_ime(cx: &mut TestAppContext) {
        let (view, cx) = host(cx);
        let add = view.read_with(cx, |host, _| host.add.clone());
        let input = add.read_with(cx, |add, _| add.input.clone());
        // Korean composing "하": marked text, not committed yet. Each key on its own, the
        // composition marked again before it.
        for key in ["enter", "escape", "tab"] {
            cx.update(|window, cx| {
                input.update(cx, |input, cx| {
                    use gpui::EntityInputHandler;
                    input.replace_and_mark_text_in_range(None, "하", None, window, cx);
                })
            });
            assert!(input.read_with(cx, |input, _| input.is_composing()));
            cx.simulate_keystrokes(key);
            let heard = view.read_with(cx, |host, _| host.heard.clone());
            assert!(heard.is_empty(), "{key} mid-composition adds or ends nothing: {heard:?}");
            assert!(add.read_with(cx, |add, _| !add.bot_menu), "{key} opens no menu");
        }
    }
}
