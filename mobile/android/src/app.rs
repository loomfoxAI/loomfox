//! The app's root: pairing until a computer is paired, then the tabs. It holds what each paired
//! computer last said and asks again every few seconds while the app is on screen: Needs you on
//! every computer (it lists every company), and the companies once. Android pauses the app off
//! screen; asking stops then and starts again on return.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, FocusHandle, KeyDownEvent, Render, Subscription, Task, WeakEntity, Window, div, prelude::*};
use loomfox_link::proto::Request;

use crate::android::navigation_bar::{NavigationBar, NavigationItem};
use crate::chats::{ChatList, Picked, Thread};
use crate::icons::{INBOX, LIST_TODO, MESSAGE_CIRCLE};
use crate::tasks::TaskList;
use crate::keep;
use crate::link::{Mac, Problem};
use crate::pair::{Done, Pairing};
use crate::style::{PAGE, TEXT, color};
use crate::ui::input::{InputEvent, TextInput};
use crate::view::{self, CompanyView, NeedExt, NeedView};
use crate::{jvm, when};

/// How often the screen on show is asked again.
const EVERY: Duration = Duration::from_secs(4);

/// A computer that turns this phone away at least this many times in a row, for at least
/// `SIGNED_OUT_FOR`, has likely signed it out, and the phone offers to forget it. The link can't
/// tell a sign-out from a computer that's too busy or rate-limiting just now (both end the
/// connection unanswered), and a refusal isn't signed, so the phone never forgets on its own.
const SIGNED_OUT_AFTER: u32 = 3;
const SIGNED_OUT_FOR: Duration = Duration::from_secs(120);
/// How long a card stays put before Approve on it counts.
pub const SETTLE: Duration = Duration::from_millis(500);

/// The tabs along the bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Needs,
    Chats,
    Tasks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    /// Not asked yet.
    Opening,
    Connected,
    Unreachable,
}

/// What one paired computer last said.
pub struct Computer {
    pub mac: Rc<Mac>,
    pub net: Net,
    pub companies: Vec<CompanyView>,
    pub needs: Vec<NeedView>,
    /// Asking now: the next round waits for this one.
    pub asking: bool,
    /// The current run of refusals: since when, and how many.
    pub refused: Option<(Instant, u32)>,
    /// It has refused this phone for a while. A refusal proves nothing about who sent it, so
    /// the phone asks before it forgets the computer.
    pub turned_away: bool,
    /// The revision it speaks (`About`), once it has said; one too old to say is 1.
    pub revision: Option<u32>,
    /// When `About` was last asked: asked again every [`ABOUT_EVERY`], since its answer names
    /// the routes the computer has now (Tailscale turned on there since), which the link keeps.
    pub asked_about: Option<Instant>,
}

/// How often `About` is asked again.
const ABOUT_EVERY: Duration = Duration::from_secs(30);

impl Computer {
    pub fn name(&self) -> &str {
        &self.mac.computer.name
    }
}

/// A need opened in full, kept as it was shown: it stays readable after it is answered and the
/// computer no longer lists it.
pub struct Opened {
    pub computer: usize,
    pub need: NeedView,
    /// How it was answered here: what was said ("approved", "declined", "answered") and when.
    pub answered: Option<(String, u64)>,
    /// The bridge's words after a reply was sent ("Sent. Theo reads it now.").
    pub sent: Option<String>,
    pub reply: Option<Entity<TextInput>>,
    /// When the page opened: Approve waits a moment after it.
    pub since: Instant,
}

pub struct Root {
    pub focus: FocusHandle,
    pub pairing: Option<Entity<Pairing>>,
    pub computers: Vec<Computer>,
    pub opened: Option<Opened>,
    /// Needs being answered (`computer:key`), and what went wrong answering one.
    pub busy: Vec<String>,
    pub errors: HashMap<String, String>,
    /// Where each card in the list sits and since when.
    pub shown: HashMap<String, (usize, Instant)>,
    pub tab: Tab,
    /// The company Chats shows.
    pub company: Option<Picked>,
    pub chats: ChatList,
    pub thread: Option<Thread>,
    pub tasks: TaskList,
    /// The task open in full: its project and id.
    pub task_open: Option<(String, String)>,
    /// The open task in full, from a computer on revision 2: who made it, its bots and steps.
    pub task_detail: Option<loomfox_link::view::TaskDetail>,
    /// Moving and starting the open task: the picker, a press under way, what came of it.
    pub task_ctl: crate::tasks::TaskControl,
    /// The sheet that makes the open task's channel.
    pub make: Option<crate::taskch::MakeSheet>,
    /// The open channel's menu is up.
    pub channel_menu: bool,
    /// The archived channels page is open, and what it lists.
    pub archived_open: bool,
    pub archived: crate::taskch::ArchivedList,
    /// The archived channel you asked to delete, waiting on the dialog.
    pub delete_ask: Option<loomfox_link::view::ChannelView>,
    /// A channel is being archived, kept or deleted, and what went wrong last.
    pub channel_busy: bool,
    pub channel_error: Option<String>,
    /// Settings is open, a sign-out is waiting on its dialog, and how the last one went.
    pub settings_open: bool,
    /// The need an alert was tapped for, waiting for its computer to list it, and since when.
    pub alert_open: Option<((String, String), Instant)>,
    pub sign_out_ask: bool,
    pub sign_out: crate::settings::SignOut,
    pub propose: crate::propose::Propose,
    /// The company sheet is open.
    pub switching: bool,
    pub search: Entity<TextInput>,
    /// When each conversation was last opened (Unix seconds), for its unread count.
    pub seen: HashMap<String, u64>,
    pub _subscriptions: Vec<Subscription>,
    _poll: Task<()>,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                let _ = this.update_in(cx, |this, window, cx| {
                    crate::alerts::test_alert();
                    if window.is_window_active() {
                        this.refresh(cx);
                        this.take_alert(window, cx);
                    }
                });
                cx.background_executor().timer(EVERY).await;
            }
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh(cx);
                this.take_alert(window, cx);
            }
        });
        let search = cx.new(|cx| TextInput::new(cx).placeholder("Search").bare().font_size(gpui::px(16.)));
        let searching = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                cx.notify();
            }
        });
        let seen = jvm::keep_read("seen").and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let mut root = Self {
            focus,
            pairing: None,
            computers: Vec::new(),
            opened: None,
            busy: Vec::new(),
            errors: HashMap::new(),
            shown: HashMap::new(),
            tab: Tab::Needs,
            company: jvm::keep_read("company").and_then(|text| serde_json::from_str(&text).ok()),
            chats: ChatList::default(),
            thread: None,
            tasks: TaskList::default(),
            task_open: None,
            task_detail: None,
            task_ctl: Default::default(),
            make: None,
            channel_menu: false,
            archived_open: false,
            archived: Default::default(),
            delete_ask: None,
            channel_busy: false,
            channel_error: None,
            settings_open: false,
            alert_open: None,
            sign_out_ask: false,
            sign_out: Default::default(),
            propose: Default::default(),
            switching: false,
            search,
            seen,
            _subscriptions: vec![activation, searching],
            _poll: poll,
        };
        root.start(cx);
        root
    }

    /// Opens a link to each paired computer, or pairing when there is none.
    fn start(&mut self, cx: &mut Context<Self>) {
        let kept = keep::computers();
        if kept.is_empty() {
            self.show_pairing(None, cx);
            return;
        }
        let keys = match keep::keys() {
            Ok(keys) => keys,
            Err(error) => {
                log::error!("keys: {error}");
                self.show_pairing(None, cx);
                return;
            },
        };
        let phone = jvm::phone_name();
        self.computers = kept
            .into_iter()
            .map(|computer| Computer {
                mac: Rc::new(Mac::start(computer, keys.clone(), phone.clone())),
                net: Net::Opening,
                companies: Vec::new(),
                needs: Vec::new(),
                asking: false,
                refused: None,
                turned_away: false,
                revision: None,
                asked_about: None,
            })
            .collect();
        self.refresh(cx);
    }

    /// Pairing, from the camera or (debug builds) with a code handed in.
    pub fn show_pairing(&mut self, code: Option<String>, cx: &mut Context<Self>) {
        let pairing = cx.new(|cx| Pairing::new(code, cx));
        let done = cx.subscribe(&pairing, |this, _, _: &Done, cx| {
            this.pairing = None;
            this.computers.clear();
            this.start(cx);
            cx.notify();
        });
        self._subscriptions.push(done);
        self.pairing = Some(pairing);
        cx.notify();
    }

    /// Asks each computer again, unless it is still answering the last round.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.pairing.is_some() {
            return;
        }
        // Debug builds pair another computer from a code handed in through a file.
        if let Some(code) = crate::scan::test_code() {
            self.show_pairing(Some(code), cx);
            return;
        }
        for ix in 0..self.computers.len() {
            if self.computers[ix].asking {
                continue;
            }
            self.computers[ix].asking = true;
            let mac = self.computers[ix].mac.clone();
            let key = mac.computer.key.clone();
            let need_companies = self.computers[ix].companies.is_empty();
            let need_revision = self.computers[ix].revision.is_none() || self.computers[ix].asked_about.is_none_or(|at| at.elapsed() >= ABOUT_EVERY);
            if need_revision {
                self.computers[ix].asked_about = Some(Instant::now());
            }
            cx.spawn(async move |this, cx| {
                // A computer too old to know `About` refuses it in words: revision 1.
                let revision = if need_revision {
                    match mac.ask::<loomfox_link::view::About>(Request::About {}).await {
                        Ok(about) => Some(about.revision),
                        Err(Problem::Said(_)) => Some(1),
                        Err(_) => None,
                    }
                } else {
                    None
                };
                let companies = if need_companies { Some(mac.ask::<Vec<CompanyView>>(Request::Companies {}).await) } else { None };
                let needs = match &companies {
                    Some(Err(problem)) => Err(problem.clone()),
                    _ => mac.call(Request::Needs {}).await.unwrap_or(Err(Problem::Unreachable)).map(view::needs),
                };
                let _ = this.update(cx, |this, cx| {
                    if let Some(computer) = this.computers.iter_mut().find(|computer| computer.mac.computer.key == key)
                        && revision.is_some()
                    {
                        computer.revision = revision;
                    }
                    this.heard(&key, companies, needs, cx)
                });
            })
            .detach();
        }
        // An open conversation keeps moving whichever tab it was opened from.
        if self.thread.is_some() || self.archived_open {
            self.refresh_chats(cx);
        }
        match self.tab {
            Tab::Chats if self.thread.is_none() && !self.archived_open => self.refresh_chats(cx),
            Tab::Tasks => self.refresh_tasks(cx),
            _ => {},
        }
        // The open task's page keeps up too, so what a move or Start binds is what it draws.
        if self.task_open.is_some() && !self.task_ctl.acting {
            self.refresh_task(cx).detach();
        }
    }

    fn heard(&mut self, key: &str, companies: Option<Result<Vec<CompanyView>, Problem>>, needs: Result<Vec<NeedView>, Problem>, cx: &mut Context<Self>) {
        let Some(ix) = self.computers.iter().position(|computer| computer.mac.computer.key == key) else { return };
        let computer = &mut self.computers[ix];
        computer.asking = false;
        let listed = matches!(companies, Some(Ok(_)));
        if let Some(Ok(companies)) = companies {
            computer.companies = companies;
        }
        match needs {
            Ok(needs) => {
                computer.net = Net::Connected;
                computer.refused = None;
                computer.turned_away = false;
                computer.needs = needs;
            },
            Err(Problem::Refused) => {
                let (since, times) = computer.refused.get_or_insert((Instant::now(), 0));
                *times += 1;
                if *times >= SIGNED_OUT_AFTER && since.elapsed() >= SIGNED_OUT_FOR {
                    computer.turned_away = true;
                }
                computer.net = Net::Unreachable;
            },
            Err(Problem::Unreachable) => computer.net = Net::Unreachable,
            Err(Problem::Said(why)) => {
                log::warn!("{}: {why}", computer.name());
                computer.net = Net::Connected;
            },
        }
        if listed && self.company.is_none() {
            self.keep_company();
            match self.tab {
                Tab::Chats => self.refresh_chats(cx),
                Tab::Tasks => self.refresh_tasks(cx),
                Tab::Needs => {},
            }
        }
        cx.notify();
    }

    /// A computer that keeps turning this phone away has signed it out: it is forgotten, and
    /// with none left the phone pairs again.
    pub fn forget(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.computers.len() {
            return;
        }
        let computer = self.computers.remove(ix);
        log::info!("forgot {}", computer.name());
        if let Err(error) = keep::forget(&computer.mac.computer.key) {
            log::error!("keep: {error}");
        }
        if self.opened.as_ref().is_some_and(|opened| opened.computer == ix) {
            self.opened = None;
        } else if let Some(opened) = self.opened.as_mut()
            && opened.computer > ix
        {
            opened.computer -= 1;
        }
        if self.company.as_ref().is_some_and(|picked| picked.computer == computer.mac.computer.key) {
            self.company = None;
            self.keep_company();
        }
        if self.computers.is_empty() {
            // With no computer left the phone's key pair has no use: it goes, and pairing
            // again makes a new one.
            jvm::keep_wipe();
            self.show_pairing(None, cx);
        }
        cx.notify();
    }

    /// The need's key across computers: the computer's pinned key, the need, and for a command
    /// its hash, so an answer never lands on another computer's need or a changed command.
    pub fn need_key(&self, computer: usize, need: &NeedView) -> String {
        let mac = self.computers.get(computer).map(|computer| computer.mac.computer.key.as_str()).unwrap_or("");
        format!("{mac}:{}:{}", need.key(), need.hash())
    }

    /// The key a card settles under: its need key and everything it draws, so the wait starts
    /// again whenever anything on the card changes, not only when it moves.
    pub fn settle_key(&self, computer: usize, need: &NeedView) -> String {
        format!("{}#{}", self.need_key(computer, need), need.drawn())
    }

    /// Whether the card under `key` (a [`Root::settle_key`]) has stayed put and unchanged long
    /// enough to take an Approve: a tap that lands just as a card appears, moves or changes was
    /// meant for something else.
    pub fn settled(&self, key: &str) -> bool {
        self.shown.get(key).is_some_and(|(_, since)| since.elapsed() >= SETTLE)
    }

    /// Notes where each card is now, and since when it has been there.
    pub fn place_cards(&mut self, keys: &[String]) {
        self.shown.retain(|key, _| keys.contains(key));
        for (at, key) in keys.iter().enumerate() {
            if self.shown.get(key).map(|(was, _)| *was) != Some(at) {
                self.shown.insert(key.clone(), (at, Instant::now()));
            }
        }
    }

    /// Every need on every computer, oldest first.
    pub fn all_needs(&self) -> Vec<(usize, &NeedView)> {
        let mut all: Vec<(usize, &NeedView)> = self.computers.iter().enumerate().flat_map(|(ix, computer)| computer.needs.iter().map(move |need| (ix, need))).collect();
        all.sort_by_key(|(_, need)| when::unix(need.asked()).unwrap_or(u64::MAX));
        all
    }

    /// Answers a need: `request` is the answer, `said` what it is called once done.
    pub fn answer(&mut self, computer: usize, need: NeedView, request: Request, said: &'static str, cx: &mut Context<Self>) {
        let key = self.need_key(computer, &need);
        if self.busy.contains(&key) {
            return;
        }
        let Some(mac) = self.computers.get(computer).map(|computer| computer.mac.clone()) else { return };
        self.busy.push(key.clone());
        self.errors.remove(&key);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = mac.call(request).await.unwrap_or(Err(Problem::Unreachable));
            let _ = this.update(cx, |this, cx| {
                this.busy.retain(|busy| *busy != key);
                match answer {
                    Ok(value) => {
                        let sent = view::sent_line(&value);
                        if let Some(listed) = this.computers.get_mut(computer) {
                            listed.needs.retain(|listed| listed.key() != need.key());
                        }
                        if let Some(opened) = this.opened.as_mut()
                            && opened.computer == computer
                            && opened.need.key() == need.key()
                        {
                            opened.answered = Some((said.to_string(), when::now()));
                            opened.sent = sent;
                        }
                    },
                    Err(problem) => {
                        this.errors.insert(key, problem_words(&problem, this.computers.get(computer).map(Computer::name).unwrap_or("your computer")));
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open(&mut self, computer: usize, need: NeedView, window: &mut Window, cx: &mut Context<Self>) {
        let reply = matches!(need, NeedView::Message { .. }).then(|| {
            let placeholder = format!("Reply to {}", need.who());
            let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder).multi_line(1).bare().font_size(gpui::px(16.)));
            let sub = cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change(_) = event {
                    cx.notify();
                }
            });
            self._subscriptions.push(sub);
            input
        });
        self.opened = Some(Opened { computer, need, answered: None, sent: None, reply, since: Instant::now() });
        cx.notify();
    }

    /// Back: from an opened need to the list. False when there is nowhere to go back to, so
    /// Android takes Back (and leaves the app).
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let went = if self.switching {
            self.switching = false;
            true
        } else if self.sign_out_ask {
            self.sign_out_ask = false;
            true
        } else if self.delete_ask.is_some() {
            self.delete_ask = None;
            true
        } else if self.channel_menu {
            self.channel_menu = false;
            true
        } else if self.make.is_some() {
            self.make = None;
            true
        } else if self.settings_open && self.opened.is_none() && self.thread.is_none() {
            self.settings_open = false;
            true
        } else if self.archived_open && self.thread.is_none() {
            self.archived_open = false;
            true
        } else {
            self.opened.take().is_some() || self.thread.take().is_some() || self.task_open.take().is_some()
        };
        // Needs you is where the app starts, so Back from another tab goes there before it
        // leaves the app.
        let went = went || (self.pairing.is_none() && self.tab != Tab::Needs && {
            self.tab = Tab::Needs;
            true
        });
        if went {
            cx.notify();
        }
        went
    }

    pub fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            match tab {
                Tab::Chats => self.refresh_chats(cx),
                Tab::Tasks => self.refresh_tasks(cx),
                Tab::Needs => {},
            }
            cx.notify();
        }
    }

    pub fn weak(cx: &Context<Self>) -> WeakEntity<Self> {
        cx.entity().downgrade()
    }
}

/// A problem in words, for under the buttons.
pub fn problem_words(problem: &Problem, computer: &str) -> String {
    match problem {
        Problem::Said(why) => why.clone(),
        Problem::Unreachable => format!("Can’t reach {computer} just now. Try again in a moment."),
        Problem::Refused => format!("{computer} turned this phone away. Try again in a moment."),
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Back reaches the app as a key, so something must hold focus: a pressed button that
        // went away takes focus with it.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        crate::probe::begin();
        crate::probe::screen(|| self.screen_id());
        let body = if let Some(pairing) = &self.pairing {
            pairing.clone().into_any_element()
        } else if self.opened.is_some() {
            self.need_page(window, cx).into_any_element()
        } else if self.thread.is_some() {
            self.thread_page(window, cx).into_any_element()
        } else if self.settings_open {
            self.settings_page(window, cx).into_any_element()
        } else if self.archived_open {
            self.archived_page(window, cx).into_any_element()
        } else if self.task_open.is_some() {
            self.task_page(window, cx).into_any_element()
        } else {
            let page = match self.tab {
                Tab::Needs => self.needs_page(window, cx).into_any_element(),
                Tab::Chats => self.chats_page(window, cx).into_any_element(),
                Tab::Tasks => self.tasks_page(window, cx).into_any_element(),
            };
            let waiting = self.all_needs().len();
            let mut needs_tab = NavigationItem::new(INBOX, INBOX, "Needs you");
            if waiting > 0 {
                needs_tab = needs_tab.badge(waiting.to_string());
            }
            let root = Root::weak(cx);
            let tabs = NavigationBar::new("tabs")
                .item(needs_tab)
                .item(NavigationItem::new(MESSAGE_CIRCLE, MESSAGE_CIRCLE, "Chats"))
                .item(NavigationItem::new(LIST_TODO, LIST_TODO, "Tasks"))
                .selected(match self.tab {
                    Tab::Needs => 0,
                    Tab::Chats => 1,
                    Tab::Tasks => 2,
                })
                .on_select(move |ix, _, cx| {
                    let tab = match *ix {
                        0 => Tab::Needs,
                        1 => Tab::Chats,
                        _ => Tab::Tasks,
                    };
                    update_root(&root, cx, |root, cx| root.show_tab(tab, cx));
                });
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(page))
                .child(tabs)
                .child(self.company_sheet(cx))
                .into_any_element()
        };
        div()
            .id("root")
            .track_focus(&self.focus)
            .size_full()
            .bg(color(PAGE))
            .text_color(color(TEXT))
            .font_family("Inter")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                // Back first puts away the keyboard of a field being typed in, as Android does.
                if !this.focus.is_focused(window) {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                } else if this.back(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(body)
            .children(crate::probe::end())
    }
}

impl Root {
    /// The screen on show, for the emulator screen tests (probe.rs). Pairing names its own.
    fn screen_id(&self) -> String {
        let page = if self.pairing.is_some() {
            "pairing".to_string()
        } else if let Some(opened) = &self.opened {
            match opened.need {
                NeedView::Command { .. } => "need-command",
                NeedView::Folder { .. } => "need-folder",
                NeedView::Message { .. } => "need-message",
                NeedView::OnMac { .. } => "need-on-mac",
            }
            .to_string()
        } else if let Some(thread) = &self.thread {
            match thread.conv {
                crate::chats::Conv::Channel(_) => "thread-channel",
                crate::chats::Conv::Dm { .. } => "thread-dm",
            }
            .to_string()
        } else if self.settings_open {
            "settings".to_string()
        } else if self.archived_open {
            "archived".to_string()
        } else if self.task_open.is_some() {
            "task".to_string()
        } else {
            match self.tab {
                Tab::Needs => "needs",
                Tab::Chats => "chats",
                Tab::Tasks => "tasks",
            }
            .to_string()
        };
        // A sheet or dialog over the page.
        let over = if self.switching {
            Some("company-sheet")
        } else if self.sign_out_ask {
            Some("sign-out-dialog")
        } else if self.delete_ask.is_some() {
            Some("delete-dialog")
        } else if self.channel_menu {
            Some("channel-menu")
        } else if self.make.is_some() {
            Some("make-channel")
        } else if self.task_open.is_some() && self.task_ctl.picked.is_some() {
            Some("task-status")
        } else {
            None
        };
        match over {
            Some(over) => format!("{page}+{over}"),
            None => page,
        }
    }
}

pub fn update_root(root: &WeakEntity<Root>, cx: &mut App, f: impl FnOnce(&mut Root, &mut Context<Root>)) {
    let _ = root.update(cx, f);
}
