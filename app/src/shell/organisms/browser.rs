//! Browser tabs: a WKWebView (through wry) placed as a child view of the app window, over the
//! tab's content area. GPUI draws the URL bar and the blank page; the web page itself is a
//! native view on top, so it is hidden whenever the tab isn't the one showing or an overlay
//! (menu, dialog) would sit under it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, SharedString, Subscription, Task,
    Window, canvas, div, prelude::*, px,
};

use crate::tokens::brand;
use crate::tokens::theme::ActiveTheme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::{InputEvent, TextInput};

const MAX_RECENT: usize = 12;

#[cfg(test)]
thread_local! {
    /// Every frame a page was placed in, for tests (they have no native window to embed in).
    pub(crate) static PLACED: RefCell<Vec<Bounds<Pixels>>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// URLs opened this run, newest first. Kept in memory only.
    static RECENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What the URL bar's text means: a URL as typed, `http://localhost:PORT` for a bare port,
/// `https://` added to something that looks like a host, and a web search for anything else.
pub fn normalize_url(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(port) = text.parse::<u16>()
        && port > 0
    {
        return Some(format!("http://localhost:{port}"));
    }
    if text.contains("://") || text.starts_with("about:") || text.starts_with("data:") {
        return Some(text.to_string());
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or(text);
    let local = host == "localhost"
        || host.starts_with("localhost:")
        || host.starts_with("127.0.0.1")
        || host.starts_with("0.0.0.0")
        || host.starts_with("[::1]");
    if local {
        return Some(format!("http://{text}"));
    }
    if !text.contains(char::is_whitespace) && host.contains('.') && !host.starts_with('.') && !host.ends_with('.') {
        return Some(format!("https://{text}"));
    }
    let mut query = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => query.push(byte as char),
            b' ' => query.push('+'),
            _ => query.push_str(&format!("%{byte:02X}")),
        }
    }
    Some(format!("https://www.google.com/search?q={query}"))
}

/// Whether the web view may load `url`. Pages can't send it to other apps (`vscode:`, `file:`,
/// system settings links): only web pages and in-page content load.
pub fn web_allowed(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme().to_ascii_lowercase().as_str(), "http" | "https" | "about" | "data" | "blob")
    })
}

fn remember(url: &str) {
    RECENT.with(|recent| {
        let mut recent = recent.borrow_mut();
        recent.retain(|old| old != url);
        recent.insert(0, url.to_string());
        recent.truncate(MAX_RECENT);
    });
}

pub fn recent_urls() -> Vec<String> {
    RECENT.with(|recent| recent.borrow().clone())
}

/// What the page reported, written by wry's callbacks and read by a polling task.
#[derive(Default)]
struct PageState {
    title: Option<String>,
    url: Option<String>,
    loading: bool,
    changed: bool,
}

/// Who drives a Browser tab through `loomfox browser`: a bot, or (`fox: None`) one of your own
/// agent sessions, which browses as you under your browser rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Driver {
    pub company: PathBuf,
    /// The bot's id; None for you.
    pub fox: Option<String>,
    pub name: String,
    pub task: Option<String>,
}

impl Driver {
    /// A tab your own agent session drives.
    pub fn you(company: PathBuf, task: Option<String>) -> Self {
        Self { company, fox: None, name: "You".into(), task }
    }

    /// The id `loomfox_core::browser` keeps its rules, log and approvals under: the bot's, or
    /// `GOD` for you.
    pub fn id(&self) -> &str {
        self.fox.as_deref().unwrap_or(loomfox_core::fox::GOD)
    }

    /// Who takes the steps, in a sentence: "Rae", or "Your session".
    pub fn who(&self) -> String {
        if self.fox.is_some() { self.name.clone() } else { "Your session".into() }
    }

    /// [`Self::who`] mid-sentence: "Rae", or "your session".
    pub fn them(&self) -> String {
        if self.fox.is_some() { self.name.clone() } else { "your session".into() }
    }

    /// "Rae's", or "Your session's".
    pub fn whose(&self) -> String {
        format!("{}'s", self.who())
    }
}

/// What a bot's tab lets a page do on its own: links and redirects follow the bot's rules.
#[derive(Default)]
struct Guard {
    driver: Option<Driver>,
    /// The site of the last step that opened a page or used an approval, which the pages it
    /// leads to may stay on.
    pass_host: Option<String>,
    /// The last address the page was kept from going to.
    blocked: Option<String>,
    /// You have the tab (you took it over, or the bot waits for you to sign in) until the bot's
    /// next step that goes ahead: what you do isn't held to its rules, so a sign-in may go
    /// through other sites (Google, Apple, the site's own login host).
    taken: bool,
    /// The sign-in approval that handed you the tab: when it's answered, the tab is the bot's again.
    signin: Option<u32>,
}

impl Guard {
    /// Whether the bot's rules block `url`'s site outright (Never): kept out even while you have
    /// the tab, and out of the page's frames.
    /// A web address whose site can't be read, or whose rules can't be, counts as blocked.
    fn never(&self, url: &str) -> bool {
        let Some(driver) = &self.driver else { return false };
        let lower = url.trim().to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return false;
        }
        let Ok(host) = loomfox_core::browser::host_of(url) else { return true };
        match loomfox_core::browser::browser(&driver.company, driver.id()) {
            Ok(rules) => host.is_empty() || rules.site(&host) == loomfox_core::browser::Policy::Never,
            Err(_) => true,
        }
    }

    /// A load inside one of the page's frames: any web page but the sites the rules block.
    pub(super) fn frame_allows(&self, url: &str) -> bool {
        web_allowed(url) && !self.never(url)
    }

    fn allows(&mut self, url: &str) -> bool {
        if !web_allowed(url) {
            return false;
        }
        let Some(driver) = &self.driver else { return true };
        if self.taken {
            return !self.never(url);
        }
        let passed = self
            .pass_host
            .as_deref()
            .is_some_and(|pass| loomfox_core::browser::host_of(url).is_ok_and(|host| host == pass));
        let allowed = passed || loomfox_core::browser::may_go(&driver.company, driver.id(), url);
        if !allowed {
            self.blocked = Some(url.to_string());
        }
        allowed
    }
}

/// A browser step of the tab's bot that waits for the user (a browser approval).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asking {
    pub n: u32,
    pub title: String,
    pub detail: String,
    /// The bot waits for the user to sign in on the page.
    pub signs_in: bool,
    /// "Always on this site" can answer it (not paying, not a sign-in).
    pub always: bool,
}

/// What the user chose on the tab's approval strip.
pub enum BrowserEvent {
    Allow(u32),
    Deny(u32),
    /// The user does the step themselves: declined for the bot.
    TakeOver(u32),
    /// Approved, and the bot takes this action on this site from now on without asking.
    Always(u32),
}

impl EventEmitter<BrowserEvent> for BrowserView {}

pub struct BrowserView {
    url_bar: Entity<TextInput>,
    /// The page to show; None shows the blank page.
    url: Option<String>,
    webview: Rc<RefCell<Option<wry::WebView>>>,
    page: Rc<RefCell<PageState>>,
    /// Set by the shell while a menu or dialog is open.
    suppressed: Rc<Cell<bool>>,
    /// Why the page can't be embedded, if it can't.
    error: Rc<RefCell<Option<String>>>,
    guard: Rc<RefCell<Guard>>,
    /// The bot's steps waiting for the user, shown on the strip above the page.
    asking: Vec<Asking>,
    /// Drawn as a tab in Code mode (its own chrome), with the driving company's name; the
    /// Companies task page keeps the plain look.
    code: Rc<RefCell<Option<String>>>,
    /// Something the Shell handed over while it drew changed what this tab shows: drawn
    /// uncached until it next renders (see [`Self::stale`]).
    redraw: Cell<bool>,
    /// The recent addresses the blank page last showed.
    recent_drawn: RefCell<Vec<String>>,
    focus: FocusHandle,
    _submit: Subscription,
    _poll: Task<()>,
}

impl BrowserView {
    pub fn new(url: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = url.filter(|url| web_allowed(url));
        let url_bar = cx.new(|cx| TextInput::new(cx).placeholder("Search or enter address, or a port like 3000"));
        if let Some(url) = &url {
            url_bar.update(cx, |input, cx| input.set_text(url.clone(), window, cx));
        }
        let submit = cx.subscribe_in(&url_bar, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Submit(text) = event
                && let Some(url) = normalize_url(text)
            {
                // The user may take a bot's tab anywhere by typing the address.
                this.pass_host(loomfox_core::browser::host_of(&url).ok());
                this.navigate(url, window, cx);
            }
        });
        let page = Rc::new(RefCell::new(PageState::default()));
        let poll_page = page.clone();
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let changed = std::mem::take(&mut poll_page.borrow_mut().changed);
                if changed && std::env::var_os("LOOMFOX_LOG_PAGES").is_some() {
                    let page = poll_page.borrow();
                    eprintln!("loomfox: page {:?} title {:?} loading={}", page.url, page.title, page.loading);
                }
                if changed {
                    let url = poll_page.borrow().url.clone();
                    let alive = this.update_in(cx, |this, window, cx| {
                        if let Some(url) = url
                            && Some(&url) != this.url.as_ref()
                            && !url.starts_with("about:")
                        {
                            this.url = Some(url.clone());
                            remember(&url);
                            if !this.url_bar.read(cx).is_focused(window) {
                                this.url_bar.update(cx, |input, cx| input.set_text(url, window, cx));
                            }
                        }
                        cx.notify();
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }
        });
        if let Some(url) = &url {
            remember(url);
        }
        Self {
            url_bar,
            url,
            webview: Rc::default(),
            page,
            suppressed: Rc::default(),
            error: Rc::default(),
            guard: Rc::default(),
            asking: Vec::new(),
            code: Rc::default(),
            redraw: Cell::new(false),
            recent_drawn: RefCell::default(),
            focus: cx.focus_handle(),
            _submit: submit,
            _poll: poll,
        }
    }

    /// A Browser tab a bot drives: links and redirects in it follow the bot's browser rules.
    pub fn for_bot(driver: Driver, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = Self::new(None, window, cx);
        view.guard.borrow_mut().driver = Some(driver);
        view
    }

    pub fn set_asking(&mut self, asking: Vec<Asking>, cx: &mut Context<Self>) {
        // A new sign-in the bot waits for hands you the tab. Only a new one: the bot's next step
        // takes the tab back even while the sign-in still waits, and so does its answer.
        {
            let mut guard = self.guard.borrow_mut();
            if let Some(ask) = asking.iter().find(|ask| ask.signs_in && !self.asking.iter().any(|old| old.n == ask.n)) {
                guard.taken = true;
                guard.signin = Some(ask.n);
            } else if let Some(n) = guard.signin
                && !asking.iter().any(|ask| ask.n == n)
            {
                guard.taken = false;
                guard.signin = None;
            }
        }
        if self.asking != asking {
            self.asking = asking;
            cx.notify();
        }
    }

    /// Code mode's chrome (`Some(company name)`) or the plain look (`None`).
    pub fn set_code_chrome(&self, company: Option<String>) {
        if *self.code.borrow() != company {
            *self.code.borrow_mut() = company;
            self.redraw.set(true);
        }
    }

    /// Whether a cached tab would show something stale: the Shell handed it a new look or let
    /// its page show again while drawing (where a notify comes too late for the frame), or the
    /// blank page's recent addresses changed in another tab.
    pub fn stale(&self) -> bool {
        self.redraw.get() || (self.url.is_none() && *self.recent_drawn.borrow() != recent_urls())
    }

    pub fn driver(&self) -> Option<Driver> {
        self.guard.borrow().driver.clone()
    }

    /// The task the bot browses for now (its approvals open sites for that task).
    pub fn set_task(&self, task: Option<String>) {
        if let Some(driver) = self.guard.borrow_mut().driver.as_mut() {
            driver.task = task;
        }
    }

    /// Lets the page go to `host` (redirects of a step the rules allowed), until the next step.
    pub fn pass_host(&self, host: Option<String>) {
        self.guard.borrow_mut().pass_host = host;
    }

    /// Take over: you drive the tab (`true`) until the bot's next step takes it back (`false`).
    pub fn set_taken(&self, taken: bool, cx: &mut Context<Self>) {
        let mut guard = self.guard.borrow_mut();
        // Taking the tab back ends any sign-in hand-off; taking it over keeps one, so answering
        // that sign-in still gives the tab back.
        if !taken {
            guard.signin = None;
        }
        if guard.taken != taken {
            guard.taken = taken;
            cx.notify();
        }
    }

    /// Whether the bot's rules let its tab be on `url` now: the site its step passed, or one it
    /// may read on its own.
    pub fn may_be_on(&self, url: &str) -> bool {
        let guard = self.guard.borrow();
        let Some(driver) = &guard.driver else { return true };
        let passed = guard
            .pass_host
            .as_deref()
            .is_some_and(|pass| loomfox_core::browser::host_of(url).is_ok_and(|host| host == pass));
        web_allowed(url) && (passed || loomfox_core::browser::may_go(&driver.company, driver.id(), url))
    }

    /// The address the page was last kept from going to, cleared.
    pub fn take_blocked(&self) -> Option<String> {
        self.guard.borrow_mut().blocked.take()
    }

    /// The page's address for your own browser: a web page only. A site that won't let an
    /// embedded browser sign in (Google's sign-in) works there, but the sign-in stays in your
    /// browser, not in this tab.
    fn external_url(&self) -> Option<String> {
        self.page_url().filter(|url| {
            let lower = url.to_ascii_lowercase();
            lower.starts_with("https://") || lower.starts_with("http://")
        })
    }

    pub fn page_url(&self) -> Option<String> {
        self.page.borrow().url.clone().filter(|url| !url.is_empty()).or_else(|| self.url.clone())
    }

    pub fn loading(&self) -> bool {
        self.page.borrow().loading
    }

    pub fn embed_error(&self) -> Option<String> {
        self.error.borrow().clone()
    }

    /// Runs `js` in the page; its result comes as JSON on the receiver. None without a page.
    pub fn eval(&self, js: &str) -> Option<async_channel::Receiver<String>> {
        let (send, receive) = async_channel::bounded(1);
        let webview = self.webview.borrow();
        webview
            .as_ref()?
            .evaluate_script_with_callback(js, move |result| {
                let _ = send.try_send(result);
            })
            .ok()?;
        Some(receive)
    }

    /// Builds the native page hidden if this tab hasn't shown yet, so a bot can use a tab it
    /// isn't looking at. It shows when the tab is next drawn.
    pub fn ensure_webview(&self, window: &mut Window) {
        let Some(url) = self.url.clone() else { return };
        if self.webview.borrow().is_some() {
            return;
        }
        let bounds = Bounds::new(gpui::point(px(0.0), px(0.0)), gpui::size(px(1280.0), px(800.0)));
        Self::place(bounds, &url, &self.webview, &self.page, &self.error, &self.guard, window);
        self.hide();
    }

    pub fn title(&self) -> String {
        let title = self.page_title();
        match self.guard.borrow().driver.as_ref() {
            Some(driver) => format!("{} · {title}", driver.name),
            None => title,
        }
    }

    fn page_title(&self) -> String {
        let page = self.page.borrow();
        if let Some(title) = page.title.as_ref().filter(|title| !title.trim().is_empty()) {
            return title.clone();
        }
        match &self.url {
            Some(url) => url.split("://").nth(1).unwrap_or(url).trim_end_matches('/').to_string(),
            None => "New tab".into(),
        }
    }

    pub fn navigate(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if !web_allowed(&url) {
            self.url_bar.update(cx, |input, cx| input.set_invalid(true, cx));
            return;
        }
        self.url_bar.update(cx, |input, cx| input.set_invalid(false, cx));
        remember(&url);
        self.url = Some(url.clone());
        {
            let mut page = self.page.borrow_mut();
            page.title = None;
            page.loading = true;
        }
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.load_url(&url);
        }
        self.url_bar.update(cx, |input, cx| input.set_text(url, window, cx));
        cx.notify();
    }

    pub fn script(&self, js: &str) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.evaluate_script(js);
        }
    }

    fn reload(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.reload();
        }
    }

    /// Hides the native page. The tab's canvas shows it again when it next paints.
    pub fn hide(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.set_visible(false);
        }
    }

    /// Whether the page is hidden under something drawn over it (a menu, a card, a sheet).
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub fn is_suppressed(&self) -> bool {
        self.suppressed.get()
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        // Only the canvas's paint shows the page again.
        if self.suppressed.replace(suppressed) && !suppressed {
            self.redraw.set(true);
        }
        if suppressed {
            self.hide();
        }
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.url.is_none() { self.url_bar.read(cx).focus_handle(cx) } else { self.focus.clone() }
    }

    /// The native view's frame for `bounds`, built on first use.
    fn place(
        bounds: Bounds<Pixels>,
        url: &str,
        slot: &Rc<RefCell<Option<wry::WebView>>>,
        page: &Rc<RefCell<PageState>>,
        error: &Rc<RefCell<Option<String>>>,
        guard: &Rc<RefCell<Guard>>,
        window: &mut Window,
    ) {
        #[cfg(test)]
        PLACED.with_borrow_mut(|placed| placed.push(bounds));
        let rect = wry::Rect {
            position: wry::dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
            size: wry::dpi::LogicalSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)).into(),
        };
        if let Some(webview) = slot.borrow().as_ref() {
            let _ = webview.set_bounds(rect);
            let _ = webview.set_visible(true);
            return;
        }
        if error.borrow().is_some() {
            return;
        }
        let title_page = page.clone();
        let load_page = page.clone();
        let nav_guard = guard.clone();
        let built = wry::WebViewBuilder::new()
            .with_url(url)
            .with_bounds(rect)
            .with_navigation_handler(move |url| nav_guard.borrow_mut().allows(&url))
            .with_document_title_changed_handler(move |title| {
                let mut page = title_page.borrow_mut();
                page.title = Some(title);
                page.changed = true;
            })
            .with_on_page_load_handler(move |event, url| {
                let mut page = load_page.borrow_mut();
                page.loading = matches!(event, wry::PageLoadEvent::Started);
                page.url = Some(url);
                page.changed = true;
            })
            .build_as_child(window);
        match built {
            Ok(webview) => {
                #[cfg(target_os = "macos")]
                {
                    let guard = guard.clone();
                    super::browser_frames::install(&webview, Box::new(move |url| guard.borrow().frame_allows(url)));
                }
                if std::env::var_os("LOOMFOX_LOG_PAGES").is_some() {
                    eprintln!("loomfox: web view embedded at {bounds:?}, frame {:?}", webview.bounds().ok());
                }
                *slot.borrow_mut() = Some(webview);
            },
            Err(failure) => {
                let message = format!("Couldn't embed a web view: {failure}");
                if std::env::var_os("LOOMFOX_LOG_PAGES").is_some() {
                    eprintln!("loomfox: {message}");
                }
                *error.borrow_mut() = Some(message);
                // Found while painting: the page's poll draws the tab again with it.
                page.borrow_mut().changed = true;
            },
        }
    }
}

impl BrowserView {
    /// Above a bot's page: whose tab it is, and its first step waiting for you with Allow once,
    /// Always on this site, Take over and Deny.
    fn strip(&self, driver: &Driver, theme: &crate::tokens::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let bar = div().flex_none().px_3().py_1p5().flex().items_center().gap_2().border_b_1().border_color(theme.border).text_xs();
        let Some(first) = self.asking.first() else {
            return bar
                .text_color(theme.muted_foreground)
                .child(format!("{} browser. Links and redirects follow its browser rules.", driver.whose()))
                .into_any_element();
        };
        let n = first.n;
        let more = self.asking.len() - 1;
        let small = |id: &'static str, label: &'static str, variant: ButtonVariant| {
            Button::new(id, label).variant(variant).size(ButtonSize::Xs)
        };
        bar.bg(brand::fox_orange().opacity(0.12))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .truncate()
                            .child(format!("{} asks: {} (#{n})", driver.who(), first.title)),
                    )
                    .when(!first.detail.is_empty() || more > 0, |this| {
                        let mut line = first.detail.clone();
                        if more > 0 {
                            if !line.is_empty() {
                                line.push_str(" · ");
                            }
                            line.push_str(&format!("{more} more waiting"));
                        }
                        this.child(div().truncate().text_color(theme.muted_foreground).child(line))
                    }),
            )
            .child(
                small("web-ask-deny", "Deny", ButtonVariant::Ghost)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::Deny(n)))),
            )
            .when(!first.signs_in, |this| {
                this.child(
                    small("web-ask-take", "Take over", ButtonVariant::Outline)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::TakeOver(n)))),
                )
            })
            .when(first.always, |this| {
                this.child(
                    small("web-ask-always", "Always on this site", ButtonVariant::Outline)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::Always(n)))),
                )
            })
            .child(
                small("web-ask-allow", if first.signs_in { "I signed in" } else { "Allow once" }, ButtonVariant::Default)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::Allow(n)))),
            )
            .into_any_element()
    }
}

impl BrowserView {
    /// Code mode's hand-off banner: a bot waits for you to sign in on its tab.
    fn signin_banner(&self, driver: &Driver, company: &str, ask: &Asking, theme: &crate::tokens::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let n = ask.n;
        let company = if company.is_empty() { "the company".to_string() } else { company.to_string() };
        div()
            .flex_none()
            .px_4()
            .py_2p5()
            .flex()
            .items_center()
            .gap_3()
            .bg(brand::fox_orange().opacity(0.10))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .truncate()
                            .child(format!("Sign in, then hand the tab back to {}", driver.them())),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(format!(
                        "{} can't see this tab or what you type. The sign-in stays with {company}.",
                        driver.who()
                    ))),
            )
            .child(
                Button::new("web-signin-cancel", "Cancel")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::Deny(n)))),
            )
            .child(
                Button::new("web-signin-back", SharedString::from(format!("Hand back to {}", driver.them())))
                    .variant(ButtonVariant::Default)
                    .size(ButtonSize::Sm)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::Allow(n)))),
            )
            .into_any_element()
    }

    /// Code mode's line under the page: who drives the tab now.
    fn status_line(&self, driver: Option<&Driver>, theme: &crate::tokens::theme::Theme) -> Option<gpui::AnyElement> {
        let driver = driver?;
        let waiting = self.asking.first().is_some_and(|ask| ask.signs_in);
        let text = if waiting {
            format!("Waiting for you · {} paused", driver.who())
        } else if let Some(ask) = self.asking.first() {
            format!("{} asks: {}", driver.who(), ask.title)
        } else if self.guard.borrow().taken {
            format!("You have the tab · {}'s next step takes it back", driver.who())
        } else {
            format!("{} browser · links and redirects follow its browser rules", driver.whose())
        };
        Some(
            div()
                .flex_none()
                .h(px(28.0))
                .px_4()
                .flex()
                .items_center()
                .border_t_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(text)
                .into_any_element(),
        )
    }
}

impl BrowserView {
    /// The page, or the blank page with recent addresses.
    fn page_body(&mut self, theme: &crate::tokens::theme::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.url.clone() {
            None => {
                self.hide();
                let recent = recent_urls();
                *self.recent_drawn.borrow_mut() = recent.clone();
                div()
                    .id("web-blank")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_8()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().pb_2().text_base().font_weight(gpui::FontWeight::SEMIBOLD).child("New tab"))
                    // Recently opened pages follow the hint, which names them: no caption above them.
                    .child(div().pb_4().text_xs().text_color(theme.muted_foreground).child(if recent.is_empty() {
                        "Type an address, a search, or just a port number (3000 opens localhost:3000)."
                    } else {
                        "Type an address, a search, or just a port number (3000 opens localhost:3000), or open one you visited lately."
                    }))
                    .children(recent.into_iter().enumerate().map(|(ix, url)| {
                        let open = url.clone();
                        div()
                            .id(("web-recent", ix))
                            .max_w(px(560.0))
                            .h(px(30.0))
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.accent))
                            .text_sm()
                            .truncate()
                            .on_click(cx.listener(move |this, _, window, cx| this.navigate(open.clone(), window, cx)))
                            .child(SharedString::from(url))
                    }))
                    .into_any_element()
            },
            Some(url) => {
                let slot = self.webview.clone();
                let page = self.page.clone();
                let error = self.error.clone();
                let guard = self.guard.clone();
                let suppressed = self.suppressed.clone();
                let failure = self.error.borrow().clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                if suppressed.get() {
                                    if let Some(webview) = slot.borrow().as_ref() {
                                        let _ = webview.set_visible(false);
                                    }
                                    return;
                                }
                                Self::place(bounds, &url, &slot, &page, &error, &guard, window);
                            },
                        )
                        .size_full(),
                    )
                    .when_some(failure, |this, failure| {
                        this.child(
                            div()
                                .debug_selector(|| "web-failure".into())
                                .absolute()
                                .inset_0()
                                .p_8()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(failure),
                        )
                    })
                    .into_any_element()
            },
        }
    }

    /// Code mode's Browser tab: the address bar with who drives, a sign-in hand-off banner,
    /// the page, and a status line.
    fn render_code(&mut self, company: &str, theme: &crate::tokens::theme::Theme, loading: bool, cx: &mut Context<Self>) -> gpui::Div {
        use crate::tokens::icons::{CHEVRON_LEFT, CHEVRON_RIGHT, EXTERNAL_LINK, ROTATE_CW, X, icon};
        let nav = |id: &'static str, glyph: &'static [u8]| {
            div()
                .id(id)
                .flex_none()
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(|style| style.bg(brand::panel_raised()))
                .child(icon(glyph).size(px(15.0)).text_color(theme.muted_foreground))
        };
        let driver = self.guard.borrow().driver.clone();
        let first = self.asking.first().cloned();
        let signs_in = first.as_ref().is_some_and(|ask| ask.signs_in);
        // While you have the tab (a take over, a sign-in the bot waits for) you drive; else the bot does.
        let yours = signs_in || self.guard.borrow().taken;
        let chip = driver.as_ref().map(|driver| {
            let who = if yours { "You".to_string() } else { driver.name.clone() };
            div()
                .flex_none()
                .h(px(28.0))
                .px_2p5()
                .flex()
                .items_center()
                .gap_1p5()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.foreground)
                .child(div().size(px(6.0)).rounded_full().bg(if yours { theme.foreground } else { brand::fox_orange() }))
                .child(format!("{who} · driving"))
        });
        let take = first.filter(|ask| !ask.signs_in).map(|ask| {
            let n = ask.n;
            Button::new("web-code-take", "Take over")
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Sm)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(BrowserEvent::TakeOver(n))))
        });
        let toolbar = div()
            .flex_none()
            .h(px(44.0))
            .px_3()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .child(nav("web-back", CHEVRON_LEFT).on_click(cx.listener(|this, _, _, _| this.script("history.back()"))))
            .child(nav("web-forward", CHEVRON_RIGHT).on_click(cx.listener(|this, _, _, _| this.script("history.forward()"))))
            .child(nav("web-reload", if loading { X } else { ROTATE_CW }).on_click(cx.listener(|this, _, _, _| {
                if this.page.borrow().loading {
                    this.script("window.stop()");
                } else {
                    this.reload();
                }
            })))
            .child(div().flex_1().min_w_0().mx_1().child(self.url_bar.clone()))
            .children(self.external_url().map(|url| {
                crate::ui::tooltip::Tooltip::new("web-external-tip", "Open in your browser")
                    .trigger(nav("web-external", EXTERNAL_LINK).on_click(move |_, _, cx| cx.open_url(&url)))
            }))
            .children(chip)
            .children(take);
        let banner = driver
            .as_ref()
            .zip(self.asking.first().filter(|ask| ask.signs_in).cloned())
            .map(|(driver, ask)| self.signin_banner(driver, company, &ask, theme, cx));
        // Other steps waiting for you keep the plain strip's answers.
        let strip = driver.as_ref().filter(|_| !signs_in && !self.asking.is_empty()).map(|driver| self.strip(driver, theme, cx));
        let status = self.status_line(driver.as_ref(), theme);
        let body = self.page_body(theme, cx);
        div()
            .track_focus(&self.focus)
            .debug_selector(|| "browser-view".into())
            // Full size: a cached tab is laid out on its own in its bounds.
            .size_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(toolbar)
            .children(banner)
            .children(strip)
            .child(body)
            .children(status)
    }
}

impl Drop for BrowserView {
    fn drop(&mut self) {
        self.hide();
    }
}

impl Focusable for BrowserView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BrowserView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_stats::count("BrowserView");
        self.redraw.set(false);
        let theme = cx.theme().clone();
        let nav = |id: &'static str, label: &'static str| {
            Button::new(id, label).variant(ButtonVariant::Ghost).size(ButtonSize::Sm)
        };
        let loading = self.page.borrow().loading;
        let code = self.code.borrow().clone();
        if let Some(company) = code {
            return self.render_code(&company, &theme, loading, cx).into_any_element();
        }
        let toolbar = div()
            .flex_none()
            .h(px(40.0))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .child(nav("web-back", "←").on_click(cx.listener(|this, _, _, _| this.script("history.back()"))))
            .child(nav("web-forward", "→").on_click(cx.listener(|this, _, _, _| this.script("history.forward()"))))
            .child(nav("web-reload", if loading { "×" } else { "↻" }).on_click(cx.listener(|this, _, _, _| {
                if this.page.borrow().loading {
                    this.script("window.stop()");
                } else {
                    this.reload();
                }
            })))
            .child(div().flex_1().min_w_0().child(self.url_bar.clone()))
            .children(self.external_url().map(|url| {
                nav("web-external", "Open in your browser").on_click(move |_, _, cx| cx.open_url(&url))
            }));
        let body = self.page_body(&theme, cx);
        let strip = self.guard.borrow().driver.clone().map(|driver| self.strip(&driver, &theme, cx));
        div()
            .track_focus(&self.focus)
            .debug_selector(|| "browser-view".into())
            // Full size: a cached tab is laid out on its own in its bounds.
            .size_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(theme.background)
            .children(strip)
            .child(toolbar)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_what_the_url_bar_gets() {
        assert_eq!(normalize_url("3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(normalize_url(" localhost:5173/app ").as_deref(), Some("http://localhost:5173/app"));
        assert_eq!(normalize_url("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(normalize_url("https://x.dev/a?b=1").as_deref(), Some("https://x.dev/a?b=1"));
        assert_eq!(normalize_url("rust gpui").as_deref(), Some("https://www.google.com/search?q=rust+gpui"));
        assert_eq!(normalize_url("c++").as_deref(), Some("https://www.google.com/search?q=c%2B%2B"));
        assert_eq!(normalize_url("   "), None);
        assert_eq!(normalize_url("0").as_deref(), Some("https://www.google.com/search?q=0"));
    }

    #[test]
    fn a_bots_tab_goes_only_where_its_rules_allow() {
        use loomfox_core::fox::{NewFox, create_fox};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        create_fox(&company, &NewFox { name: "rae".into(), role: "researcher".into(), ..NewFox::default() }).unwrap();
        loomfox_core::browser::add_site(&company, "rae", "shop.example.com").unwrap();

        let mut mine = Guard::default();
        assert!(mine.allows("https://other.example.org/"), "a tab the user drives goes anywhere on the web");
        assert!(!mine.allows("file:///etc/passwd"));

        let driver = Driver { company, fox: Some("rae".into()), name: "Rae".into(), task: None };
        let mut bots = Guard { driver: Some(driver), ..Guard::default() };
        assert!(bots.allows("https://shop.example.com/kilns"));
        assert!(bots.allows("about:blank"));
        assert!(!bots.allows("https://other.example.org/login"));
        assert_eq!(bots.blocked.take().as_deref(), Some("https://other.example.org/login"));
        bots.pass_host = Some("other.example.org".into());
        assert!(bots.allows("https://other.example.org/next"), "a step the rules let through keeps its redirects");
        assert!(!bots.allows("file:///etc/passwd"));

        bots.pass_host = None;
        bots.taken = true;
        assert!(bots.allows("https://accounts.google.com/o/oauth2"), "a tab you have isn't held to the bot's rules");
        assert!(!bots.allows("file:///etc/passwd"));
        bots.taken = false;
        assert!(!bots.allows("https://accounts.google.com/o/oauth2"), "the bot's step takes the tab back");

        loomfox_core::browser::set_site(&bots.driver.as_ref().unwrap().company, "rae", "tracker.example.net", loomfox_core::browser::Policy::Never).unwrap();
        bots.taken = true;
        assert!(!bots.allows("https://tracker.example.net/"), "a site the rules block stays blocked while you have the tab");
        assert!(bots.frame_allows("https://newassets.hcaptcha.com/captcha/v1/static/hcaptcha.html"), "a page's frames load");
        assert!(!bots.frame_allows("https://ads.tracker.example.net/frame"), "but not from a site the rules block");
        assert!(!bots.frame_allows("file:///etc/passwd"));
        assert!(!bots.frame_allows("https://bad_host!.example.net/"), "an address whose site can't be read stays out");
    }

    #[test]
    fn the_web_view_loads_only_web_pages() {
        assert!(web_allowed("https://example.com"));
        assert!(web_allowed("HTTP://localhost:3000"));
        assert!(web_allowed("about:blank"));
        for refused in ["file:///etc/passwd", "vscode://file/x", "javascript:alert(1)", "x-apple.systempreferences:x"] {
            assert!(!web_allowed(refused), "{refused}");
        }
    }
}
