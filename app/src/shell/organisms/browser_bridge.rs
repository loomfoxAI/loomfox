//! The app's side of `loomfox browser`: steps arrive on `browser.sock` (`loomfox_host::browser`)
//! and run here, one at a time, in a Browser tab that belongs to the bot (`Driver`). Each step
//! is checked with `loomfox_core::browser::gate` first: a step the rules refuse, or that waits
//! for the user's approval, never reaches the page. Every step is logged to the bot's
//! `browser.jsonl`. Pages are read as text plus numbered elements; the page's words go back to
//! the bot as information, not instructions.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, AsyncApp, Entity, WindowHandle};
use loomfox_core::approval::{self, Kind, Status};
use loomfox_core::browser::{self, Element, Gate, Outcome, Step};
use serde_json::{Value, json};

use crate::data::WorktreeRow;
use crate::shell::Shell;
use crate::shell::organisms::browser::{Asking, BrowserEvent, BrowserView, Driver};
use crate::shell::templates::companies::NeedAction;
use crate::tabs::{OpenTab, Tab};

/// How long a step waits for its page to settle.
const SETTLE: Duration = Duration::from_secs(15);
/// How long a script in the page may take.
const SCRIPT: Duration = Duration::from_secs(10);

/// Reads the page: its text, and its visible links, buttons and fields, numbered by
/// `data-loomfox-ref` for the steps that follow.
const READ_JS: &str = r#"(() => {
  const clean = (text) => (text || '').replace(/\s+/g, ' ').trim();
  const shown = (el) => {
    const box = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    return box.width > 0 && box.height > 0 && style.visibility !== 'hidden' && style.display !== 'none';
  };
  const role = (el) => {
    const tag = el.tagName.toLowerCase();
    const type = (el.getAttribute('type') || '').toLowerCase();
    if (tag === 'a') return 'link';
    if (tag === 'button' || ['submit', 'button', 'reset', 'image'].includes(type)) return 'button';
    if (tag === 'select') return 'menu';
    if (type === 'checkbox' || type === 'radio') return type;
    if (type === 'password') return 'password field';
    if (tag === 'input' || tag === 'textarea' || el.isContentEditable) return 'text field';
    return el.getAttribute('role') || tag;
  };
  const label = (el) => {
    const type = (el.getAttribute('type') || '').toLowerCase();
    let text = el.getAttribute('aria-label') || (el.labels && el.labels[0] && el.labels[0].innerText)
      || el.innerText || (['submit', 'button', 'reset'].includes(type) ? el.value : '')
      || el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('name')
      || (el.querySelector && el.querySelector('img[alt]') && el.querySelector('img[alt]').alt) || '';
    text = clean(text).slice(0, 120);
    const field = (el.tagName === 'INPUT' && !['submit', 'button', 'reset', 'image', 'checkbox', 'radio', 'password'].includes(type)) || el.tagName === 'TEXTAREA';
    if (field && el.value && !el.dataset.loomfoxSecret) text += ' = "' + clean(el.value).slice(0, 80) + '"';
    if ((type === 'checkbox' || type === 'radio') && el.checked) text += ' (checked)';
    return text;
  };
  document.querySelectorAll('[data-loomfox-ref]').forEach((el) => el.removeAttribute('data-loomfox-ref'));
  const elements = [];
  const query = 'a[href], button, input:not([type=hidden]), select, textarea, summary, [role=button], [role=link], [role=checkbox], [role=tab], [role=menuitem], [contenteditable=true]';
  for (const el of document.querySelectorAll(query)) {
    if (elements.length >= 300) break;
    if (el.disabled || !shown(el)) continue;
    const n = elements.length + 1;
    el.setAttribute('data-loomfox-ref', String(n));
    elements.push({ n, role: role(el), label: label(el) });
  }
  const text = (document.body ? document.body.innerText : '').replace(/\n{3,}/g, '\n\n').slice(0, 20000);
  return JSON.stringify({ url: location.href, title: document.title, text, elements });
})()"#;

fn element_js(n: u32, body: &str) -> String {
    format!(
        r#"(() => {{
  const el = document.querySelector('[data-loomfox-ref="{n}"]');
  if (!el) return JSON.stringify(null);
  const tag = el.tagName.toLowerCase();
  const kind = (el.getAttribute('type') || '').toLowerCase();
  {body}
}})()"#
    )
}

/// What element `n` is, before a step on it.
fn describe_js(n: u32) -> String {
    element_js(
        n,
        r#"const label = (el.getAttribute('aria-label') || el.innerText
    || (['submit', 'button', 'reset'].includes(kind) ? el.value : '') || el.getAttribute('placeholder')
    || el.getAttribute('title') || el.getAttribute('name') || '').replace(/\s+/g, ' ').trim().slice(0, 120);
  const submit = (tag === 'button' && (kind === '' || kind === 'submit') && !!el.form) || (tag === 'input' && (kind === 'submit' || kind === 'image'));
  return JSON.stringify({ tag, kind, role: el.getAttribute('role') || '', label,
    href: tag === 'a' ? el.href : '', download: tag === 'a' && el.hasAttribute('download'), submit });"#,
    )
}

/// Takes `step` on element `n`; returns "ok" or why not.
fn act_js(n: u32, step: &str, text: &str) -> String {
    let text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    let body = match step {
        "fill" => format!(
            r#"if (kind === 'password') return JSON.stringify('Bots don\'t type passwords.');
  const text = {text};
  el.scrollIntoView({{ block: 'center' }});
  el.focus();
  if (tag === 'select') {{
    const option = Array.from(el.options).find((o) => o.value === text || o.text.trim() === text);
    if (!option) return JSON.stringify('No choice "' + text + '" in that menu.');
    el.value = option.value;
  }} else if (el.isContentEditable) {{
    el.textContent = text;
  }} else if (tag === 'input' || tag === 'textarea') {{
    const proto = tag === 'textarea' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, text);
  }} else {{
    return JSON.stringify('That element isn\'t a field to type in.');
  }}
  el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  return JSON.stringify('ok');"#
        ),
        _ => r#"el.scrollIntoView({ block: 'center' });
  if (el.focus) el.focus();
  el.click();
  return JSON.stringify('ok');"#
            .into(),
    };
    element_js(n, &body)
}

struct Job {
    request: Value,
    reply: std::sync::mpsc::Sender<Value>,
}

fn reply(status: &str, message: impl Into<String>) -> Value {
    json!({ "status": status, "message": message.into() })
}

/// Listens on `browser.sock` for this app, and runs the steps that arrive on `window`.
pub fn start(window: WindowHandle<Shell>, cx: &mut App) {
    let Some(dir) = loomfox_host::dir() else { return };
    let (send, jobs) = async_channel::unbounded::<Job>();
    let served = loomfox_host::browser::serve(&dir, move |request| {
        let (reply_to, answer) = std::sync::mpsc::channel();
        if send.send_blocking(Job { request, reply: reply_to }).is_err() {
            return reply("failed", "The Loomfox app is closing.");
        }
        answer
            .recv_timeout(loomfox_host::browser::REPLY)
            .unwrap_or_else(|_| reply("failed", "The Loomfox browser didn't answer in time."))
    });
    if let Err(error) = served {
        eprintln!("loomfox: browser socket: {error}");
        return;
    }
    cx.spawn(async move |cx| {
        while let Ok(job) = jobs.recv().await {
            let answer = run(&job.request, window, cx).await;
            let _ = job.reply.send(answer);
        }
    })
    .detach();
}

/// Your row for a Browser tab your session drives: the You row (no bot, no task) whose folder
/// holds `dir`, the deepest when several do, else the first You row.
pub(in crate::shell) fn you_row<'a>(rows: &'a [WorktreeRow], dir: Option<&std::path::Path>) -> Option<&'a WorktreeRow> {
    let yours = || rows.iter().filter(|row| row.fox.is_none() && row.task.is_none());
    dir.and_then(|dir| yours().filter(|row| dir.starts_with(&row.path)).max_by_key(|row| row.path.components().count()))
        .or_else(|| yours().next())
}

impl Shell {
    /// Who a request is for (a bot, or you), checked against the companies this app shows, and
    /// the folder its session runs in.
    pub(in crate::shell) fn browser_driver(&self, request: &Value) -> Result<(Driver, Option<PathBuf>), String> {
        let path = request["company"].as_str().unwrap_or_default();
        let company = self
            .companies
            .iter()
            .find(|company| company.path.as_os_str() == path)
            .ok_or("That company isn't open in the Loomfox app.")?;
        let fox = request["worker"].as_str().unwrap_or_default();
        let task = request["task"].as_str().filter(|task| !task.is_empty()).map(String::from);
        let dir = request["dir"].as_str().filter(|dir| !dir.is_empty()).map(PathBuf::from);
        if fox == loomfox_core::fox::GOD {
            return Ok((Driver::you(company.path.clone(), task), dir));
        }
        let profile = company
            .profiles
            .iter()
            .find(|profile| profile.id == fox)
            .ok_or_else(|| format!("{} has no bot {fox}.", company.name))?;
        Ok((Driver { company: company.path.clone(), fox: Some(profile.id.clone()), name: profile.name.clone(), task }, dir))
    }

    /// The driver's Browser tab, made if it has none: a bot's in the row of its task (else its
    /// own row), yours in the You row of `dir` (the folder your session runs in), else of the
    /// company's first project with one.
    pub(in crate::shell) fn bot_browser(
        &mut self,
        driver: Driver,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<Entity<BrowserView>, String> {
        self.driver_browser(driver, None, window, cx)
    }

    /// [`Self::bot_browser`], with the folder a session of yours runs in.
    pub(in crate::shell) fn driver_browser(
        &mut self,
        driver: Driver,
        dir: Option<&std::path::Path>,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Result<Entity<BrowserView>, String> {
        let existing = self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::browser).find(|view| {
            view.read(cx).driver().is_some_and(|own| own.company == driver.company && own.fox == driver.fox)
        });
        if let Some(view) = existing.cloned() {
            view.read(cx).set_task(driver.task.clone());
            return Ok(view);
        }
        let company = self.companies.iter().find(|company| company.path == driver.company).ok_or("That company isn't open.")?;
        let row = match driver.fox.as_deref() {
            Some(fox) => company
                .rows
                .iter()
                .find(|row| driver.task.is_some() && row.task.as_ref().map(|task| &task.key) == driver.task.as_ref())
                .or_else(|| company.rows.iter().find(|row| row.fox.as_deref() == Some(fox))),
            None => you_row(&company.rows, dir),
        }
        .or_else(|| company.rows.first())
        .ok_or("The company has no project to hold a Browser tab.")?;
        let path = row.path.clone();
        let fox = driver.fox.clone();
        let view = cx.new(|cx| BrowserView::for_bot(driver, window, cx));
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        // The strip answers for the tab's own company, which may not be the selected one.
        cx.subscribe_in(&view, window, |this, view, event: &BrowserEvent, window, cx| {
            let Some(company) = view.read(cx).driver().map(|driver| driver.company) else { return };
            match *event {
                BrowserEvent::Allow(n) => this.decide_in(company, n, Status::Approved, None, cx),
                BrowserEvent::Deny(n) => this.decide_in(company, n, Status::Declined, None, cx),
                BrowserEvent::TakeOver(n) => this.take_over_in(company, n, window, cx),
                BrowserEvent::Always(n) => this.allow_always_in(company, n, cx),
            }
        })
        .detach();
        self.push_tab(&path, OpenTab { tab: Tab::Browser(view.clone()), fox, name: None }, cx);
        self.sync_browser_asks(cx);
        cx.notify();
        Ok(view)
    }

    /// Puts each bot's waiting browser approvals on the strip of its Browser tab.
    pub(in crate::shell) fn sync_browser_asks(&mut self, cx: &mut gpui::Context<Self>) {
        let now = loomfox_core::time::now_secs();
        let views: Vec<Entity<BrowserView>> =
            self.tab_sets.values().flat_map(|set| set.tabs()).filter_map(OpenTab::browser).cloned().collect();
        for view in views {
            let Some(driver) = view.read(cx).driver() else { continue };
            let asking: Vec<Asking> = self
                .companies
                .iter()
                .find(|company| company.path == driver.company)
                .map(|company| {
                    let mut asking: Vec<Asking> = company
                        .home
                        .approvals
                        .iter()
                        .filter(|item| item.kind == Kind::Browser && item.waiting(now))
                        .filter_map(|item| {
                            let step = item.browser.as_ref().filter(|step| step.fox == driver.id())?;
                            Some(Asking {
                                n: item.n,
                                title: item.title.clone(),
                                detail: step.detail.clone(),
                                signs_in: step.action == "signin",
                                always: browser::ACTIONS.iter().any(|action| action.key == step.action && action.can_be_own),
                            })
                        })
                        .collect();
                    asking.sort_by_key(|ask| ask.n);
                    asking
                })
                .unwrap_or_default();
            view.update(cx, |view, cx| view.set_asking(asking, cx));
        }
    }

    /// "Always on this site" on browser approval `n` of the company at `company`: the step is
    /// approved, and from then on the bot takes that action on that site without asking. Only
    /// the user's click calls this.
    pub(in crate::shell) fn allow_always_in(&mut self, company: PathBuf, n: u32, cx: &mut gpui::Context<Self>) {
        let step = approval::get(&company, &n.to_string()).ok().filter(|item| !item.status.decided()).and_then(|item| item.browser);
        let Some(step) = step else {
            self.co.error = Some(format!("Approval {n} isn't waiting any more."));
            cx.notify();
            return;
        };
        // A press too soon after the last decision is dropped: no rule is written for it.
        if !self.press_decide_in(company.clone(), n, Status::Approved, Some(ALWAYS), cx) {
            return;
        }
        if self.co.error.is_none() {
            match browser::always_on_site(&company, &step.fox, &step.host, &step.action) {
                // The rule lets the step go from now on: the one-time grant is spent, so it can't
                // outlive the rule.
                Ok(()) => {
                    if let Err(why) = approval::get(&company, &n.to_string()).and_then(|item| approval::mark_used(&item)) {
                        self.co.error = Some(why);
                    }
                },
                Err(why) => self.co.error = Some(why),
            }
        }
        self.sync_browser_asks(cx);
        cx.notify();
    }

    /// Take over on a browser approval: the bot's step is declined, and its Browser tab goes to
    /// the step's page for you to do it yourself. In Code the tab opens; elsewhere the mode stays
    /// and the tab is waiting there when you next open Code.
    pub(in crate::shell) fn take_over_browser(&mut self, n: u32, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        let Some(company) = self.current_company().map(|company| company.path.clone()) else { return };
        self.take_over_in(company, n, window, cx);
    }

    /// [`Self::take_over_browser`] for approval `n` of the company at `company`.
    fn take_over_in(&mut self, company: PathBuf, n: u32, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        let Some(company) = self.companies.iter().find(|own| own.path == company) else { return };
        let Some(item) = company.home.approvals.iter().find(|item| item.n == n).cloned() else { return };
        let Some(step) = item.browser.clone() else { return };
        let driver = if step.fox == loomfox_core::fox::GOD {
            Driver::you(company.path.clone(), item.task.clone())
        } else {
            let name = company.profile(&step.fox).map(|fox| fox.name.clone()).unwrap_or_else(|| step.fox.clone());
            Driver { company: company.path.clone(), fox: Some(step.fox.clone()), name, task: item.task.clone() }
        };
        // A sign-in is the user's to do: it stays waiting for "I signed in".
        if step.action != "signin" {
            self.decide_step_in(driver.company.clone(), n, Status::Declined, Some(TOOK_OVER), cx);
        }
        let view = match self.bot_browser(driver, window, cx) {
            Ok(view) => view,
            Err(why) => {
                self.co.error = Some(why);
                return;
            },
        };
        // The tab goes to the step's page, wherever it has been since, and its site's pages may
        // come and go (a sign-in form's answer) while you have it.
        let elsewhere = view.read(cx).page_url().as_deref() != Some(step.url.as_str());
        // You have the tab now: what you do on it isn't held to the bot's rules.
        view.update(cx, |view, cx| view.set_taken(true, cx));
        if !step.url.is_empty() {
            view.update(cx, |view, cx| {
                view.pass_host(browser::host_of(&step.url).ok());
                if elsewhere {
                    view.navigate(step.url.clone(), window, cx);
                }
            });
        }
        let found = self.tab_sets.iter().find_map(|(path, set)| {
            set.panes.iter().find_map(|(pane, tabs)| {
                tabs.tabs.iter().position(|tab| tab.browser() == Some(&view)).map(|ix| (path.clone(), *pane, ix))
            })
        });
        let Some((path, pane, ix)) = found else { return };
        if self.mode == crate::shell::CODE_MODE {
            self.need_action(NeedAction::OpenTab(path, pane, ix), window, cx);
            return;
        }
        // Elsewhere the answer is given where you are, and the mode stays (only the top nav
        // changes it): the tab is the one its pane shows when you next open Code.
        if let Some(set) = self.tab_sets.get_mut(&path)
            && let Some(tabs) = set.panes.get_mut(&pane)
            && ix < tabs.tabs.len()
        {
            set.focused = pane;
            tabs.active = ix;
        }
        cx.notify();
    }
}

/// The note on a browser approval answered with "Always on this site".
const ALWAYS: &str = "Always on this site.";

/// The note on a browser approval the user took over.
const TOOK_OVER: &str = "The user took over the browser to do this step.";

/// Runs `js` in the bot's page and returns its result (a JSON string, decoded).
async fn eval(view: &Entity<BrowserView>, window: WindowHandle<Shell>, js: &str, cx: &mut AsyncApp) -> Option<Value> {
    let receiver = window.update(cx, |_, _, cx| view.read(cx).eval(js)).ok()??;
    let deadline = Instant::now() + SCRIPT;
    loop {
        match receiver.try_recv() {
            Ok(result) => {
                let text: String = serde_json::from_str(&result).ok()?;
                return serde_json::from_str(&text).ok();
            },
            Err(async_channel::TryRecvError::Closed) => return None,
            Err(async_channel::TryRecvError::Empty) if Instant::now() > deadline => return None,
            Err(async_channel::TryRecvError::Empty) => cx.background_executor().timer(Duration::from_millis(50)).await,
        }
    }
}

/// Waits for the page to finish loading.
async fn settle(view: &Entity<BrowserView>, window: WindowHandle<Shell>, cx: &mut AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(400)).await;
    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        let loading = window.update(cx, |_, _, cx| view.read(cx).loading()).unwrap_or(false);
        if !loading {
            return;
        }
        cx.background_executor().timer(Duration::from_millis(150)).await;
    }
}

/// A step as it goes in the bot's step log.
struct Entry<'a> {
    driver: &'a Driver,
    project: Option<&'a str>,
    step: &'a str,
    action: &'a str,
    url: &'a str,
    detail: &'a str,
}

fn log(entry: &Entry, outcome: Outcome, approval: Option<u32>, note: &str) {
    let step = Step {
        ts: loomfox_core::time::now(),
        step: entry.step.into(),
        action: entry.action.into(),
        url: entry.url.into(),
        detail: entry.detail.into(),
        task: entry.driver.task.clone(),
        project: entry.project.map(String::from),
        outcome,
        approval,
        note: note.into(),
    };
    if let Err(error) = browser::log_step(&entry.driver.company, entry.driver.id(), &step) {
        eprintln!("loomfox: browser step log: {error}");
    }
}

/// Quotes text for an approval's detail, shortened.
/// Types the bot's saved sign-in for the page's site into its password form. The password goes
/// from the Keychain into the page, never to the bot. With none saved, the user signs in in the
/// tab (when "Pause when a page asks for a password" is on). Returns the approval it used;
/// `Err` is the answer to send, already logged.
async fn sign_in(
    view: &Entity<BrowserView>,
    window: WindowHandle<Shell>,
    entry: &Entry<'_>,
    account: &str,
    cx: &mut AsyncApp,
) -> Result<Option<u32>, Value> {
    let driver = entry.driver;
    let fail = |outcome: Outcome, status: &str, why: String| {
        log(entry, outcome, None, &why);
        reply(status, why)
    };
    let rules = browser::browser(&driver.company, driver.id()).map_err(|why| fail(Outcome::Failed, "failed", why))?;
    let host = browser::host_of(entry.url).unwrap_or_default();
    let request = |action: &str, detail: String| browser::Request {
        fox: driver.id().to_string(),
        action: action.into(),
        url: entry.url.into(),
        detail,
        task: driver.task.clone(),
        project: entry.project.map(String::from),
    };
    let mut ask = |request: browser::Request, waiting: &dyn Fn(u32) -> String| -> Result<Option<u32>, Value> {
        match browser::ask_password(&driver.company, &request) {
            Err(why) => Err(fail(Outcome::Failed, "failed", why)),
            Ok(Gate::Refused(why)) => Err(fail(Outcome::Refused, "refused", why)),
            Ok(Gate::Waiting(item)) => {
                log(entry, Outcome::Asked, Some(item.n), "");
                let _ = window.update(cx, |shell, _, cx| shell.reload(cx));
                Err(json!({ "status": "waiting", "message": waiting(item.n), "approval": item.n }))
            },
            Ok(Gate::Go { approval }) => Ok(approval),
        }
    };
    let account = Some(account.trim()).filter(|account| !account.is_empty());
    let Some(saved) = browser::sign_in_for(&rules, &host, account) else {
        if let Some(account) = account {
            return Err(fail(Outcome::Refused, "refused", format!("Loomfox has no saved sign-in for {account} on {host}.")));
        }
        if !rules.pause_for_password {
            return Err(fail(
                Outcome::Refused,
                "refused",
                match driver.fox {
                    Some(_) => format!(
                        "Loomfox has no saved sign-in for {host}, and {} doesn't pause for passwords. Ask the user to save one in Settings › {} › Browser.",
                        driver.name, driver.name
                    ),
                    None => format!("Loomfox has no saved sign-in for {host}, and your browser rules don't pause for passwords."),
                },
            ));
        }
        let waiting = |n: u32| {
            format!(
                "Waiting for the user to sign in on {host} in your Browser tab (approval #{n}). Do other work and run `loomfox browser sign-in` again once it's approved."
            )
        };
        return ask(request("signin", format!("Sign in on {host}")), &waiting);
    };
    let mut used = None;
    if rules.ask_each_password {
        let waiting = |n: u32| {
            let again = account.map(|account| format!(" --as '{}'", account.replace('\'', "'\\''"))).unwrap_or_default();
            format!("Waiting for the user's approval #{n} to fill the saved password on {host}. Run `loomfox browser sign-in{again}` again once it's approved.")
        };
        used = ask(request("password", format!("Fill the saved sign-in for {}", saved.username)), &waiting)?;
    }
    let password = match browser::password(&driver.company, driver.id(), &saved) {
        Ok(Some(password)) => password,
        Ok(None) => {
            let why = format!("The password for {} on {} isn't in the Keychain anymore. Ask the user to save it again.", saved.username, saved.host);
            return Err(fail(Outcome::Failed, "failed", why));
        },
        Err(why) => return Err(fail(Outcome::Failed, "failed", why)),
    };
    let done = eval(view, window, &sign_in_js(&saved, &password), cx).await;
    drop(password);
    let done = done.as_ref().and_then(Value::as_str).unwrap_or("The page didn't take the sign-in.").to_string();
    if done != "ok" {
        return Err(fail(Outcome::Failed, "failed", done));
    }
    Ok(used)
}

/// Fills the first shown password field on the page, and the username field before it, when
/// the page is still on the sign-in's site and on https (or this machine).
fn sign_in_js(saved: &browser::SignIn, password: &str) -> String {
    let text = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(() => {{
  const host = {host}, user = {user}, pass = {pass};
  const here = location.hostname.toLowerCase().replace(/^www\./, '');
  if (here !== host && !here.endsWith('.' + host)) return JSON.stringify('This page isn\'t on ' + host + ' anymore.');
  const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname);
  if (location.protocol !== 'https:' && !local) return JSON.stringify('Loomfox fills passwords only on https pages.');
  const shown = (el) => {{
    const box = el.getBoundingClientRect(), style = getComputedStyle(el);
    return box.width > 0 && box.height > 0 && !el.disabled && style.visibility !== 'hidden' && Number(style.opacity) > 0;
  }};
  const field = Array.from(document.querySelectorAll('input[type=password]')).find(shown);
  if (!field) return JSON.stringify('There is no password field on this page.');
  const scope = field.form || document;
  const named = Array.from(scope.querySelectorAll('input[autocomplete=username]')).find(shown);
  const before = Array.from(scope.querySelectorAll('input')).filter((el) => shown(el)
    && ['', 'text', 'email', 'tel'].includes((el.getAttribute('type') || '').toLowerCase())
    && (el.compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING));
  const set = (el, value) => {{
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, value);
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }};
  const name = named || before[before.length - 1];
  if (name) set(name, user);
  set(field, pass);
  // A page's "show password" makes it a text field: reading the page still leaves it out.
  field.dataset.loomfoxSecret = '1';
  return JSON.stringify('ok');
}})()"#,
        host = text(&saved.host),
        user = text(&saved.username),
        pass = text(password),
    )
}

fn quoted(text: &str) -> String {
    let short: String = text.chars().take(60).collect();
    if short.len() < text.len() { format!("\u{201c}{short}\u{2026}\u{201d}") } else { format!("\u{201c}{short}\u{201d}") }
}

async fn run(request: &Value, window: WindowHandle<Shell>, cx: &mut AsyncApp) -> Value {
    let step = request["step"].as_str().unwrap_or_default().to_string();
    if browser::action_for(&step).is_none() {
        return reply("refused", format!("There is no browser step {step}."));
    }
    let (driver, dir) = match window.update(cx, |shell, _, _| shell.browser_driver(request)) {
        Ok(Ok(found)) => found,
        Ok(Err(why)) => return reply("failed", why),
        Err(_) => return reply("failed", "The Loomfox window is closed."),
    };
    let view = match window.update(cx, |shell, window, cx| shell.driver_browser(driver.clone(), dir.as_deref(), window, cx)) {
        Ok(Ok(view)) => view,
        Ok(Err(why)) => return reply("failed", why),
        Err(_) => return reply("failed", "The Loomfox window is closed."),
    };
    let text = request["text"].as_str().unwrap_or_default().to_string();
    let target = match request["target"].as_str() {
        Some(target) => match target.trim().trim_start_matches('[').trim_end_matches(']').parse::<u32>() {
            Ok(n) => Some(n),
            Err(_) => return reply("failed", format!("{target} isn't an element number from `loomfox browser read`.")),
        },
        None => None,
    };
    let url = if step == "open" {
        request["url"].as_str().unwrap_or_default().trim().to_string()
    } else {
        match window.update(cx, |_, _, cx| view.read(cx).page_url()).ok().flatten() {
            Some(url) => url,
            None => {
                return reply(
                    "failed",
                    format!("Nothing is open in {} browser yet. Start with `loomfox browser open URL`.", driver.whose()),
                );
            },
        }
    };
    let element: Option<Element> = match target {
        Some(n) => match eval(&view, window, &describe_js(n), cx).await {
            Some(value) if !value.is_null() => serde_json::from_value(value).ok(),
            _ => {
                return reply("failed", format!("There is no element [{n}] on this page now. Run `loomfox browser read` for the numbers."));
            },
        },
        None => None,
    };
    let project = request["project"].as_str();
    let action = match browser::step_action(&step, element.as_ref()) {
        Ok(action) => action,
        Err(why) => {
            let entry = Entry { driver: &driver, project, step: &step, action: "", url: &url, detail: "" };
            log(&entry, Outcome::Refused, None, &why);
            return reply("refused", why);
        },
    };
    let label = element.as_ref().map(|element| quoted(&element.label)).unwrap_or_default();
    let detail = match step.as_str() {
        "open" | "read" => String::new(),
        "back" => "Go back a page".into(),
        "sign-in" => "Sign in on the page".into(),
        "fill" => format!("Type {} into {label}", quoted(&text)),
        _ => match action {
            "send" => format!("Send with {label}"),
            "pay" => format!("Press {label} to pay"),
            "download" => format!("Download from {label}"),
            _ => format!("Click {label}"),
        },
    };
    let entry = Entry { driver: &driver, project, step: &step, action, url: &url, detail: &detail };
    let gate = browser::gate(
        &driver.company,
        &browser::Request {
            fox: driver.id().to_string(),
            action: action.into(),
            url: url.clone(),
            detail: detail.clone(),
            task: driver.task.clone(),
            project: project.map(String::from),
        },
    );
    let mut approval = match gate {
        Err(why) => {
            log(&entry, Outcome::Failed, None, &why);
            return reply("failed", why);
        },
        Ok(Gate::Refused(why)) => {
            log(&entry, Outcome::Refused, None, &why);
            return reply("refused", why);
        },
        Ok(Gate::Waiting(item)) => {
            let message = format!(
                "Waiting for the user's approval #{} ({}). Do other work and run this step again once it's approved.",
                item.n, item.title
            );
            log(&entry, Outcome::Asked, Some(item.n), "");
            // Needs you and the tab's strip show it now.
            let _ = window.update(cx, |shell, _, cx| shell.reload(cx));
            return json!({ "status": "waiting", "message": message, "approval": item.n });
        },
        Ok(Gate::Go { approval }) => approval,
    };
    let host = browser::host_of(&url).ok().filter(|host| !host.is_empty());
    let _ = window.update(cx, |_, window, cx| {
        view.update(cx, |view, cx| {
            // An open or back may land on the site it was allowed, and so may the pages an approved
            // step leads to (an approval opens a site that asks first for that step only).
            // "Always on this site" lets the step's pages stay on that site, as its approval would,
            // and no further.
            let always = host.as_deref().is_some_and(|host| {
                browser::browser(&driver.company, driver.id()).is_ok_and(|rules| rules.always_allows(host, action))
            });
            let passes = step == "open"
                || step == "back"
                || (approval.is_some() || always) && browser::approval_opens(&driver.company, driver.id(), &url);
            view.pass_host(if passes { host.clone() } else { None });
            // The bot's step takes the tab back from you.
            view.set_taken(false, cx);
            view.take_blocked();
            if step == "open" {
                view.navigate(url.clone(), window, cx);
                view.ensure_webview(window);
            }
        })
    });
    if let Some(failure) = window.update(cx, |_, _, cx| view.read(cx).embed_error()).ok().flatten() {
        log(&entry, Outcome::Failed, approval, &failure);
        return reply("failed", failure);
    }
    match (step.as_str(), target) {
        ("open" | "read", _) => {},
        ("sign-in", _) => match sign_in(&view, window, &entry, &text, cx).await {
            Ok(used) => approval = used.or(approval),
            Err(answer) => {
                // Waiting for the user, the sign-in hasn't happened: its site approval counts on retry.
                if answer["status"] == "waiting"
                    && let Some(n) = approval
                    && let Ok(item) = approval::get(&driver.company, &n.to_string())
                    && let Err(why) = approval::give_back(&item)
                {
                    return reply("failed", why);
                }
                return answer;
            },
        },
        ("back", _) => {
            let _ = window.update(cx, |_, _, cx| view.read(cx).script("history.back()"));
        },
        (_, Some(n)) => {
            let done = eval(&view, window, &act_js(n, &step, &text), cx).await;
            let done = done.as_ref().and_then(Value::as_str).unwrap_or("The page didn't take the step.");
            if done != "ok" {
                log(&entry, Outcome::Failed, approval, done);
                return reply("failed", done);
            }
        },
        (_, None) => return reply("failed", format!("Say which element to {step}, by its number.")),
    }
    if step != "read" {
        settle(&view, window, cx).await;
    }
    let page = eval(&view, window, READ_JS, cx).await;
    // The page may have moved since the step was let through (a redirect, a script, or while you
    // had the tab): its text goes back only if the rules let the bot be where it is now.
    // Both the address read with the text and where the tab is now must be allowed.
    let read_at = page.as_ref().and_then(|page| page["url"].as_str()).map(String::from);
    let now = window.update(cx, |_, _, cx| view.read(cx).page_url()).ok().flatten();
    let off = [read_at, now].into_iter().flatten().find(|at| {
        !window.update(cx, |_, _, cx| view.read(cx).may_be_on(at)).unwrap_or(false)
    });
    if let Some(off) = off {
        let site = browser::host_of(&off).ok().filter(|host| !host.is_empty()).unwrap_or_else(|| "another site".into());
        let why = format!("The page is now on {site}, which the rules don't allow on its own. Open it with `loomfox browser open` to ask.");
        log(&entry, Outcome::Refused, approval, &why);
        return reply("refused", why);
    }
    let blocked = window.update(cx, |_, _, cx| view.read(cx).take_blocked()).ok().flatten();
    let note = blocked
        .map(|blocked| {
            format!("The page tried to go to {blocked}, which the rules don't allow on its own. Open it with `loomfox browser open` to ask.")
        })
        .unwrap_or_default();
    log(&entry, Outcome::Done, approval, &note);
    match page {
        Some(page) => json!({ "status": "done", "page": page, "message": note, "approval": approval }),
        None => json!({ "status": "done", "message": format!("Done, but the page couldn't be read yet. Try `loomfox browser read`. {note}") }),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::you_row;
    use crate::data::{TaskRow, WorktreeRow};
    use crate::shell::organisms::browser::Driver;

    fn row(path: &str, fox: Option<&str>, task: bool) -> WorktreeRow {
        let task = task.then(|| TaskRow {
            key: "3".into(),
            n: None,
            id: None,
            goal: None,
            parent: None,
            deps: Vec::new(),
            blocked: None,
            title: String::new(),
            body: String::new(),
            status: loomfox_core::task::TaskStatus::Todo,
            agent: None,
            base: None,
            branch: None,
            ahead: None,
            legacy: false,
            updated: String::new(),
            pr: None,
            merges_on_github: false,
            merged: None,
            archived: false,
            labels: Vec::new(),
        });
        WorktreeRow {
            project: 0,
            kind: loomfox_core::WorktreeKind::Main,
            fox: fox.map(String::from),
            label: "main".into(),
            path: PathBuf::from(path),
            exists: true,
            task,
        }
    }

    #[test]
    fn your_sessions_tab_goes_to_the_you_row_it_runs_in() {
        let rows = vec![
            row("/co/projects/shop/work/3", Some("rae"), true),
            row("/co/projects/shop/repo", None, false),
            row("/co/projects/test/repo", None, false),
            row("/co/projects/test/work/4", None, true),
        ];
        let at = |dir: Option<&str>| you_row(&rows, dir.map(Path::new)).map(|row| row.path.to_string_lossy().to_string());
        assert_eq!(at(Some("/co/projects/test/repo/src")).as_deref(), Some("/co/projects/test/repo"));
        assert_eq!(at(Some("/co/projects/shop/repo")).as_deref(), Some("/co/projects/shop/repo"));
        // Not a bot's row nor a task's, even when the session runs inside it: your first row then.
        assert_eq!(at(Some("/co/projects/shop/work/3")).as_deref(), Some("/co/projects/shop/repo"));
        assert_eq!(at(None).as_deref(), Some("/co/projects/shop/repo"));
        assert_eq!(you_row(&rows[..1], None).map(|row| row.path.clone()), None);
    }

    #[test]
    fn a_tab_you_drive_keeps_your_rules_under_god() {
        let you = Driver::you(PathBuf::from("/co"), None);
        assert_eq!((you.id(), you.who().as_str(), you.whose().as_str()), (loomfox_core::fox::GOD, "Your session", "Your session's"));
        let rae = Driver { company: PathBuf::from("/co"), fox: Some("rae".into()), name: "Rae".into(), task: None };
        assert_eq!((rae.id(), rae.who().as_str(), rae.whose().as_str()), ("rae", "Rae", "Rae's"));
        assert_ne!(you.fox, rae.fox);
    }
}
