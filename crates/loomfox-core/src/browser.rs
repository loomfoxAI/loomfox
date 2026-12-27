//! What a worker may do in the Loomfox browser: the sites it may open, what it may do on a page
//! without asking, and the safety switches. Kept in the worker's `fox.toml` under `[browser]`:
//!
//! ```toml
//! [browser]
//! sites = [{ host = "kilnsupply.example.com", access = "allowed" }]
//! other_sites = "ask"
//! ask_each_password = false
//! pause_for_password = true
//!
//! [browser.actions]
//! send = "ask"
//! ```
//!
//! Absent keys take the defaults below. A listed site covers its subdomains too
//! (`example.com` covers `shop.example.com`); the most specific entry wins.
//!
//! [`gate`] applies the rules to one step a worker wants to take: it goes ahead, waits for a
//! browser approval (`approval::Kind::Browser`), or is refused. Every step is written to the
//! worker's `foxes/{id}/browser.jsonl` ([`log_step`]), which the task's Steps panel reads.
//!
//! You browse too: an agent session that runs as you (no bot) drives the browser as [`GOD`],
//! with the same rules, approvals and log, kept in the company's `you/` folder instead of a
//! bot's: `you/browser.toml` (the same `[browser]` table) and `you/browser.jsonl`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::approval::{self, Approval, BrowserStep, Kind, NewApproval, Status};
use crate::fox::{GOD, fox_dir, set_table_value, with_table_value};
use crate::time;

/// How an action or a site is treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// The worker does it without asking.
    Own,
    /// The worker asks you first.
    Ask,
    /// The worker never does it.
    Never,
}

impl Policy {
    pub const ALL: [Policy; 3] = [Policy::Own, Policy::Ask, Policy::Never];

    pub fn key(self) -> &'static str {
        match self {
            Policy::Own => "own",
            Policy::Ask => "ask",
            Policy::Never => "never",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|policy| policy.key() == key)
    }
}

/// An action on a page: its key, the words the settings page shows, its default, and whether it
/// can be done without asking.
pub struct Action {
    pub key: &'static str,
    pub label: &'static str,
    pub default: Policy,
    /// `false`: "On its own" is refused (paying always asks).
    pub can_be_own: bool,
}

/// The actions, in the order the settings page shows them.
pub const ACTIONS: &[Action] = &[
    Action { key: "read", label: "Open pages and read them", default: Policy::Own, can_be_own: true },
    Action { key: "click", label: "Click links and type in search", default: Policy::Own, can_be_own: true },
    Action { key: "fill", label: "Fill in forms", default: Policy::Own, can_be_own: true },
    Action { key: "send", label: "Send a form or a message, post", default: Policy::Ask, can_be_own: true },
    Action { key: "pay", label: "Pay or buy", default: Policy::Ask, can_be_own: false },
    Action { key: "download", label: "Download a file", default: Policy::Ask, can_be_own: true },
];

/// A site the worker may (or may not) open, by host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub host: String,
    /// `Own`: allowed; `Ask`: asks before opening it; `Never`: blocked.
    pub access: Policy,
}

/// A worker's browser rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browser {
    pub sites: Vec<Site>,
    /// Any site not listed: `Ask` or `Never` (never `Own`).
    pub other_sites: Policy,
    /// One per [`ACTIONS`] entry, in that order.
    pub actions: Vec<Policy>,
    /// Ask before each password is filled.
    pub ask_each_password: bool,
    /// Pause and hand you the tab when a page asks for a password Loomfox doesn't have.
    pub pause_for_password: bool,
    /// Saved sign-ins; their passwords are in the Keychain, never in `fox.toml`.
    pub sign_ins: Vec<SignIn>,
    /// Actions you allowed on one site for good ("Always on this site").
    pub always: Vec<Always>,
}

/// An action the worker takes on one site without asking, because you chose "Always on this
/// site" on one of its browser approvals. The host matches exactly (not its subdomains).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Always {
    pub host: String,
    pub action: String,
}

/// A saved sign-in for a site: its username. The password is in the Keychain ([`password`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    pub host: String,
    pub username: String,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            sites: Vec::new(),
            other_sites: Policy::Ask,
            actions: ACTIONS.iter().map(|action| action.default).collect(),
            ask_each_password: false,
            pause_for_password: true,
            sign_ins: Vec::new(),
            always: Vec::new(),
        }
    }
}

impl Browser {
    /// The policy for action `key` (`None`: no such action).
    pub fn action(&self, key: &str) -> Option<Policy> {
        ACTIONS.iter().position(|action| action.key == key).map(|ix| self.actions[ix])
    }

    /// How `host` is treated: its own entry or the most specific one for a parent domain, else
    /// [`Browser::other_sites`]. An IP address matches only its own entry, in both directions.
    pub fn site(&self, host: &str) -> Policy {
        let host = host.to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let ip = host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok();
        self.sites
            .iter()
            .filter(|site| {
                let site_ip = site.host.starts_with('[') || site.host.parse::<std::net::Ipv4Addr>().is_ok();
                site.host == host
                    || (!ip && !site_ip && host.strip_suffix(site.host.as_str()).is_some_and(|rest| rest.ends_with('.')))
            })
            .max_by_key(|site| site.host.len())
            .map_or(self.other_sites, |site| site.access)
    }

    /// Whether "Always on this site" covers action `key` on `host`. Never for an action that
    /// can't be done on its own (paying).
    pub fn always_allows(&self, host: &str, key: &str) -> bool {
        let host = host.to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let can = ACTIONS.iter().any(|action| action.key == key && action.can_be_own);
        can && self.always.iter().any(|always| always.host == host && always.action == key)
    }

    /// What the rules say about doing action `key` on `host`.
    pub fn check(&self, host: &str, key: &str) -> Verdict {
        let Some(action) = ACTIONS.iter().find(|action| action.key == key) else {
            return Verdict::Refuse(format!("There is no browser action {key}."));
        };
        let site = self.site(host);
        let policy = self.action(key).unwrap_or(Policy::Never);
        if site == Policy::Never {
            return Verdict::Refuse(format!("{host} is blocked in this bot's browser rules."));
        }
        if policy == Policy::Never {
            return Verdict::Refuse(format!("\"{}\" is set to Never in this bot's browser rules.", action.label));
        }
        if self.always_allows(host, key) {
            return Verdict::Go;
        }
        match (site == Policy::Ask, policy == Policy::Ask) {
            (false, false) => Verdict::Go,
            (site, action) => Verdict::Ask { site, action },
        }
    }
}

/// What the rules say about one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The worker does it on its own.
    Go,
    /// You decide first: because the site asks first (`site`), the action does (`action`), or both.
    Ask { site: bool, action: bool },
    /// The rules forbid it, and why.
    Refuse(String),
}

/// The steps a worker can ask for, and the action whose rule each one follows. The app may
/// treat a step as a stricter action once it sees the page (a click on a form's submit button is
/// `send`, typing in a search box is `click`).
pub const STEPS: &[(&str, &str)] = &[
    ("open", "read"),
    ("read", "read"),
    ("back", "read"),
    ("click", "click"),
    ("fill", "fill"),
    ("send", "send"),
    ("pay", "pay"),
    ("download", "download"),
    ("sign-in", "fill"),
];

/// The action whose rule step `step` follows.
pub fn action_for(step: &str) -> Option<&'static str> {
    STEPS.iter().find(|(name, _)| *name == step).map(|(_, action)| *action)
}

/// The host whose rules apply to `url`: http and https pages only (`about:blank` is no site and
/// needs no rule, so it is `""`).
pub fn host_of(url: &str) -> Result<String, String> {
    let text = url.trim();
    let lower = text.to_ascii_lowercase();
    if lower == "about:blank" {
        return Ok(String::new());
    }
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("Bots browse web pages only (http or https), not {text}."));
    }
    // As the browser reads it: an international name in its ASCII (punycode) form, a bad port
    // refused.
    let parsed = url::Url::parse(text).map_err(|error| format!("{text} isn't a web address ({error})."))?;
    normalize_host(parsed.host_str().unwrap_or_default())
}

/// How long a declined step keeps the worker from asking again: a day.
pub const DECLINED_SECS: u64 = 86_400;

/// A step a worker wants to take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub fox: String,
    /// A [`ACTIONS`] key.
    pub action: String,
    /// The page it is on, or the one it wants to open.
    pub url: String,
    /// What it does there, in a few words for you: "Click “Request a quote”".
    pub detail: String,
    pub task: Option<String>,
    pub project: Option<String>,
}

/// What [`gate`] decided.
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    /// Take the step; `approval` is the browser approval it used, if one.
    Go { approval: Option<u32> },
    /// It waits for you: this approval is in Needs you.
    Waiting(Box<Approval>),
    /// Not allowed, and why.
    Refused(String),
}

fn decided_since(item: &Approval, since: u64) -> bool {
    item.decided_at.as_deref().and_then(time::parse_rfc3339).is_some_and(|at| at >= since)
}

/// The browser approvals for `fox`'s steps on `host` for `task`.
fn browser_approvals(company: &Path, fox: &str, task: Option<&str>, host: &str) -> Vec<(Approval, BrowserStep)> {
    fox_approvals(company, fox, task).into_iter().filter(|(_, step)| step.host == host).collect()
}

/// `fox`'s browser approvals for `task` on any site.
fn fox_approvals(company: &Path, fox: &str, task: Option<&str>) -> Vec<(Approval, BrowserStep)> {
    approval::list(company)
        .into_iter()
        .filter(|item| item.kind == Kind::Browser && item.task.as_deref() == task)
        .filter_map(|item| {
            let step = item.browser.clone()?;
            (step.fox == fox).then_some((item, step))
        })
        .collect()
}

/// Whether a page in `fox`'s browser may go to `url` on its own (a link, a redirect, a form's
/// answer): in-page content (`about:`, `data:`, `blob:`) always may, and a web page when its site
/// is allowed and reading pages doesn't ask. An approval is one step, so it opens no site for
/// later pages. Asks for nothing: a page that may not go there stays where it is, and the bot
/// opens the address itself to ask.
pub fn may_go(company: &Path, fox: &str, url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if ["about:", "data:", "blob:"].iter().any(|scheme| lower.starts_with(scheme)) {
        return true;
    }
    let (Ok(rules), Ok(host)) = (browser(company, fox), host_of(url)) else { return false };
    rules.check(&host, "read") == Verdict::Go
}

/// Whether the pages a step approved on `url`'s site leads to may stay on that site: when reading
/// pages there would only ask because the site asks first, which the approval answered.
pub fn approval_opens(company: &Path, fox: &str, url: &str) -> bool {
    let (Ok(rules), Ok(host)) = (browser(company, fox), host_of(url)) else { return false };
    matches!(rules.check(&host, "read"), Verdict::Go | Verdict::Ask { action: false, .. })
}

/// An element of a page, as the browser describes it before a step on it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Element {
    /// Lowercase tag name: `a`, `button`, `input`…
    pub tag: String,
    /// An input's or button's `type`, lowercase.
    pub kind: String,
    pub role: String,
    pub label: String,
    pub href: String,
    /// A link with a `download` attribute.
    pub download: bool,
    /// A button that sends its form.
    pub submit: bool,
}

const PAY_WORDS: &[&str] =
    &["pay", "buy", "purchase", "place order", "checkout", "check out", "subscribe", "donate", "confirm order"];
const FILE_ENDINGS: &[&str] = &[
    ".zip", ".dmg", ".pkg", ".exe", ".msi", ".pdf", ".tar", ".gz", ".tgz", ".7z", ".rar", ".iso", ".csv", ".xlsx",
    ".docx", ".apk", ".deb", ".rpm",
];

/// The action a step on `element` follows: the step's own, or a stricter one the element shows
/// it is. Clicking a form's submit button sends the form, a button that says "Pay" or "Buy"
/// pays, and a link to a file downloads it. A password field is never filled by a bot.
pub fn step_action(step: &str, element: Option<&Element>) -> Result<&'static str, String> {
    let base = action_for(step).ok_or_else(|| format!("There is no browser step {step}."))?;
    let Some(element) = element else { return Ok(base) };
    if base == "fill" && element.tag == "input" && element.kind == "password" {
        return Err("Bots don't type passwords. Run `loomfox browser sign-in`: Loomfox fills a saved sign-in, or the user signs in.".into());
    }
    if base == "read" || base == "fill" {
        return Ok(base);
    }
    let words: Vec<String> =
        element.label.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let spaced = format!(" {} ", words.join(" "));
    let says = |phrase: &str| spaced.contains(&format!(" {phrase} "));
    let rank = |action: &str| ["click", "send", "download", "pay"].iter().position(|known| *known == action).unwrap_or(0);
    let mut action = base;
    let mut raise = |to: &'static str| {
        if rank(to) > rank(action) {
            action = to;
        }
    };
    if element.submit {
        raise("send");
    }
    let path = element.href.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    if element.download || FILE_ENDINGS.iter().any(|ending| path.ends_with(ending)) {
        raise("download");
    }
    if PAY_WORDS.iter().any(|word| says(word)) {
        raise("pay");
    }
    Ok(action)
}

/// Applies `request.fox`'s rules to one step. A step the rules leave to you (its site asks first,
/// its action asks, or both) goes ahead only with an approved browser approval for that action
/// on that site and task, and one approval is one step (Allow once). Without one it files an
/// approval (or points at the one already waiting); a step you declined in the last
/// [`DECLINED_SECS`] is refused rather than asked again. Nothing here approves anything.
pub fn gate(company: &Path, request: &Request) -> Result<Gate, String> {
    let rules = browser(company, &request.fox)?;
    let host = match host_of(&request.url) {
        Ok(host) => host,
        Err(why) => return Ok(Gate::Refused(why)),
    };
    let label = ACTIONS.iter().find(|action| action.key == request.action).map(|action| action.label);
    let (site_asks, action_asks) = if host.is_empty() {
        (false, false)
    } else {
        match rules.check(&host, &request.action) {
            Verdict::Go => return Ok(Gate::Go { approval: None }),
            Verdict::Refuse(why) => return Ok(Gate::Refused(why)),
            Verdict::Ask { site, action } => (site, action),
        }
    };
    if !site_asks && !action_asks {
        return Ok(if label.is_some() {
            Gate::Go { approval: None }
        } else {
            Gate::Refused(format!("There is no browser action {}.", request.action))
        });
    }
    let now = time::now_secs();
    let since = now.saturating_sub(DECLINED_SECS);
    let mine = browser_approvals(company, &request.fox, request.task.as_deref(), &host);
    let grant = mine
        .iter()
        .find(|(item, step)| item.allows() && !step.used && step.action == request.action);
    if let Some((item, _)) = grant {
        approval::mark_used(item)?;
        return Ok(Gate::Go { approval: Some(item.n) });
    }
    if let Some((item, _)) = mine.iter().rev().find(|(item, step)| item.waiting(now) && step.action == request.action) {
        return Ok(Gate::Waiting(Box::new(item.clone())));
    }
    let declined = mine.iter().rev().find(|(item, step)| {
        matches!(item.status, Status::Declined | Status::ChangesRequested)
            && decided_since(item, since)
            && (step.action == request.action || site_asks)
    });
    if let Some((item, _)) = declined {
        let note = item.decision_note.as_deref().map(|note| format!(": {note}")).unwrap_or_default();
        return Ok(Gate::Refused(format!("The user declined this in approval #{}{note}", item.n)));
    }
    let label = label.unwrap_or_default();
    let title = match request.action.as_str() {
        "read" => format!("Open {host}"),
        "click" => format!("Click on {host}"),
        "fill" => format!("Fill in a form on {host}"),
        "send" => format!("Send a form on {host}"),
        "pay" => format!("Pay on {host}"),
        "download" => format!("Download a file from {host}"),
        other => format!("{other} on {host}"),
    };
    let mut why = Vec::new();
    if site_asks {
        why.push(format!("{host} isn't on {} allowed sites.", if request.fox == GOD { "your" } else { "this bot's" }));
    }
    if action_asks {
        why.push(format!("\"{label}\" is set to Ask me."));
    }
    let detail: String = request.detail.chars().filter(|c| !c.is_control()).take(200).collect();
    let made = approval::create(
        company,
        &NewApproval {
            kind: Kind::Browser,
            title,
            summary: if detail.is_empty() { why.join(" ") } else { format!("{detail}. {}", why.join(" ")) },
            on_approval: if request.fox == GOD { "Your session takes this one step." } else { "The bot takes this one step." }.into(),
            requested_by: request.fox.clone(),
            project: request.project.clone(),
            task: request.task.clone(),
            browser: Some(BrowserStep {
                fox: request.fox.clone(),
                action: request.action.clone(),
                host: host.clone(),
                url: request.url.chars().filter(|c| !c.is_control()).take(2000).collect(),
                detail,
                used: false,
            }),
            ..NewApproval::default()
        },
    )?;
    Ok(Gate::Waiting(Box::new(made)))
}

/// How a step ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    /// Waiting for a browser approval.
    Asked,
    Refused,
    Failed,
}

/// One line of a worker's `browser.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub ts: String,
    /// The step's name ([`STEPS`]).
    pub step: String,
    /// The action whose rule it followed.
    pub action: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The project the task is in (task keys repeat across projects).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<u32>,
    /// Why it was refused or failed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// The folder a driver's browser files are in: a bot's own, or `you/` for [`GOD`] (refused when
/// it is a link or not a folder; with `make`, made when it isn't there yet, so reading never
/// makes it).
fn driver_dir(company: &Path, id: &str, make: bool) -> Result<std::path::PathBuf, String> {
    if id != GOD {
        return fox_dir(company, id);
    }
    let dir = company.join("you");
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_dir() => {},
        Ok(_) => return Err(format!("{} isn't a plain folder.", dir.display())),
        Err(_) if make => std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?,
        Err(_) => {},
    }
    Ok(dir)
}

fn steps_file(company: &Path, id: &str, make: bool) -> Result<std::path::PathBuf, String> {
    Ok(driver_dir(company, id, make)?.join("browser.jsonl"))
}

/// Adds `step` to worker `id`'s browser log.
pub fn log_step(company: &Path, id: &str, step: &Step) -> Result<(), String> {
    let path = steps_file(company, id, true)?;
    let mut line = serde_json::to_vec(step).map_err(|error| error.to_string())?;
    line.push(b'\n');
    crate::fs::append_line(&path, &line).map_err(|error| format!("{}: {error}", path.display()))
}

/// Worker `id`'s browser steps, oldest first; with `task`, only that task's.
pub fn steps(company: &Path, id: &str, task: Option<&str>) -> Vec<Step> {
    let Some(text) = steps_file(company, id, false).ok().and_then(|path| crate::read_regular(&path)) else { return Vec::new() };
    text.lines()
        .filter_map(|line| serde_json::from_str::<Step>(line).ok())
        .filter(|step| task.is_none_or(|task| step.task.as_deref() == Some(task)))
        .collect()
}

/// Every worker's browser steps for `task` (its key) in `project`, oldest first: (worker id, step).
pub fn task_steps(company: &Path, project: &str, task: &str) -> Vec<(String, Step)> {
    let mut all: Vec<(String, Step)> = worker_ids(company)
        .into_iter()
        .flat_map(|id| {
            steps(company, &id, Some(task))
                .into_iter()
                .filter(|step| step.project.as_deref() == Some(project))
                .map(move |step| (id.clone(), step))
        })
        .collect();
    all.sort_by(|a, b| a.1.ts.cmp(&b.1.ts));
    all
}

/// When each worker last took a browser step, in seconds since the epoch.
pub fn last_steps(company: &Path) -> std::collections::HashMap<String, u64> {
    worker_ids(company)
        .into_iter()
        .filter_map(|id| {
            let last = steps(company, &id, None).iter().filter_map(|step| crate::time::parse_rfc3339(&step.ts)).max()?;
            Some((id, last))
        })
        .collect()
}

/// Every bot's id, and [`GOD`] when you have browsed.
fn worker_ids(company: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(company.join("foxes"))
        .map(|entries| entries.flatten().filter_map(|entry| entry.file_name().to_str().map(String::from)).collect())
        .unwrap_or_default();
    if company.join("you/browser.jsonl").is_file() {
        ids.push(GOD.to_string());
    }
    ids
}

/// The file a driver's `[browser]` rules are in: a bot's `fox.toml`, or `you/browser.toml`.
fn fox_toml(company: &Path, id: &str) -> Result<std::path::PathBuf, String> {
    rules_file(company, id, true)
}

fn rules_file(company: &Path, id: &str, make: bool) -> Result<std::path::PathBuf, String> {
    Ok(driver_dir(company, id, make)?.join(if id == GOD { "browser.toml" } else { "fox.toml" }))
}

/// Reads worker `id`'s browser rules. Unknown or missing values take their defaults, and a stored
/// "on its own" for paying or for unlisted sites is read as "ask".
pub fn browser(company: &Path, id: &str) -> Result<Browser, String> {
    let path = rules_file(company, id, false)?;
    let fox: toml::Table = crate::read_regular(&path).and_then(|text| text.parse().ok()).unwrap_or_default();
    let mut out = Browser::default();
    let Some(table) = fox.get("browser").and_then(|v| v.as_table()) else { return Ok(out) };
    let policy = |value: Option<&toml::Value>| value.and_then(|v| v.as_str()).and_then(Policy::parse);
    if let Some(sites) = table.get("sites").and_then(|v| v.as_array()) {
        for site in sites {
            let (Some(host), Some(access)) = (site.get("host").and_then(|v| v.as_str()), policy(site.get("access"))) else { continue };
            let Ok(host) = normalize_host(host) else { continue };
            if !out.sites.iter().any(|known| known.host == host) {
                out.sites.push(Site { host, access });
            }
        }
    }
    if let Some(other) = policy(table.get("other_sites")) {
        out.other_sites = if other == Policy::Own { Policy::Ask } else { other };
    }
    if let Some(actions) = table.get("actions").and_then(|v| v.as_table()) {
        for (ix, action) in ACTIONS.iter().enumerate() {
            if let Some(set) = policy(actions.get(action.key)) {
                out.actions[ix] = if set == Policy::Own && !action.can_be_own { Policy::Ask } else { set };
            }
        }
    }
    if let Some(on) = table.get("ask_each_password").and_then(|v| v.as_bool()) {
        out.ask_each_password = on;
    }
    if let Some(on) = table.get("pause_for_password").and_then(|v| v.as_bool()) {
        out.pause_for_password = on;
    }
    for entry in table.get("always").and_then(|v| v.as_array()).into_iter().flatten() {
        let text = |key: &str| entry.get(key).and_then(|v| v.as_str()).unwrap_or_default();
        let (Ok(host), action) = (normalize_host(text("host")), text("action")) else { continue };
        let known = out.always.iter().any(|own| own.host == host && own.action == action);
        if ACTIONS.iter().any(|own| own.key == action && own.can_be_own) && !known {
            out.always.push(Always { host, action: action.to_string() });
        }
    }
    for entry in table.get("sign_ins").and_then(|v| v.as_array()).into_iter().flatten() {
        let text = |key: &str| entry.get(key).and_then(|v| v.as_str()).map(str::trim).unwrap_or_default();
        let (Ok(host), username) = (normalize_host(text("host")), text("username")) else { continue };
        let known = out.sign_ins.iter().any(|own| own.host == host && own.username == username);
        if !username.is_empty() && !known {
            out.sign_ins.push(SignIn { host, username: username.to_string() });
        }
    }
    Ok(out)
}

/// `kilnsupply.example.com` from what someone typed: a host, or an address with a scheme, path or
/// port. Lowercased, without `www.`.
pub fn normalize_host(input: &str) -> Result<String, String> {
    let bad = || format!("“{}” isn't a site. Type one like example.com.", input.trim());
    let mut text = input.trim().to_ascii_lowercase();
    // Only a scheme before the path counts: `example.com/?u=https://other.example` is example.com.
    if let Some(at) = text.find("://").filter(|&at| !text[..at].contains(['/', '?', '#'])) {
        text = text[at + 3..].to_string();
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    if let Some(rest) = host.strip_prefix('[') {
        let ip = rest.split_once(']').map_or("", |(ip, _)| ip);
        return ip.parse::<std::net::Ipv6Addr>().map(|ip| format!("[{ip}]")).map_err(|_| bad());
    }
    let host = host.split(':').next().unwrap_or("");
    if host == "localhost" {
        return Ok(host.to_string());
    }
    let host = host.strip_prefix("www.").unwrap_or(host).trim_end_matches('.');
    let label_ok = |label: &str| {
        !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if host.len() > 253 || !host.contains('.') || !host.split('.').all(label_ok) {
        return Err(bad());
    }
    Ok(host.to_string())
}

/// How long after the user approves a sign-in it counts on another site.
const SIGNED_IN_SECS: u64 = 15 * 60;

/// The Keychain service saved sign-ins are under.
const KEYCHAIN_SERVICE: &str = "Loomfox browser sign-in";

/// A sign-in's Keychain account: the company folder, the worker, the site and the username.
fn keychain_account(company: &Path, id: &str, sign_in: &SignIn) -> String {
    format!("{} {id} {} {}", company.display(), sign_in.host, sign_in.username)
}

/// Saves a sign-in for a site: the username in `fox.toml`, the password in the Keychain.
/// Returns the site's host.
pub fn add_sign_in(company: &Path, id: &str, site: &str, username: &str, password: &str) -> Result<String, String> {
    let host = normalize_host(site)?;
    let username = username.trim();
    if username.is_empty() {
        return Err("Type the username or email for this site.".into());
    }
    if password.is_empty() {
        return Err("Type the password for this site.".into());
    }
    let sign_in = SignIn { host: host.clone(), username: username.to_string() };
    crate::platform::set_secret(KEYCHAIN_SERVICE, &keychain_account(company, id, &sign_in), password)?;
    let mut all = browser(company, id)?.sign_ins;
    if !all.contains(&sign_in) {
        all.push(sign_in);
    }
    write_sign_ins(company, id, &all)?;
    Ok(host)
}

/// Deletes a saved sign-in and its password.
pub fn remove_sign_in(company: &Path, id: &str, host: &str, username: &str) -> Result<(), String> {
    let sign_in = SignIn { host: host.to_string(), username: username.to_string() };
    crate::platform::delete_secret(KEYCHAIN_SERVICE, &keychain_account(company, id, &sign_in))?;
    let mut all = browser(company, id)?.sign_ins;
    all.retain(|own| own != &sign_in);
    write_sign_ins(company, id, &all)
}

/// The saved sign-in for a page on `host`: one for the host itself, else for the closest parent
/// domain (`shop.example.com` uses one saved for `example.com`). An IP address matches only its own.
/// `username` picks one of several; without it, the first saved for the closest site.
pub fn sign_in_for(rules: &Browser, host: &str, username: Option<&str>) -> Option<SignIn> {
    let host = host.strip_prefix("www.").unwrap_or(host);
    let mut matching: Vec<&SignIn> = rules
        .sign_ins
        .iter()
        .filter(|own| {
            own.host == host
                || (host.parse::<std::net::Ipv4Addr>().is_err()
                    && !host.starts_with('[')
                    && host.strip_suffix(own.host.as_str()).is_some_and(|rest| rest.ends_with('.')))
        })
        .filter(|own| username.is_none_or(|username| own.username == username))
        .collect();
    matching.sort_by_key(|own| std::cmp::Reverse(own.host.len()));
    matching.first().map(|own| (*own).clone())
}

/// A saved sign-in's password, from the Keychain. Only the app reads it, to type it into the
/// page; it never goes to a worker.
pub fn password(company: &Path, id: &str, sign_in: &SignIn) -> Result<Option<String>, String> {
    crate::platform::secret(KEYCHAIN_SERVICE, &keychain_account(company, id, sign_in))
}

fn write_sign_ins(company: &Path, id: &str, all: &[SignIn]) -> Result<(), String> {
    let list = all
        .iter()
        .map(|own| {
            let mut entry = toml::Table::new();
            entry.insert("host".into(), toml::Value::String(own.host.clone()));
            entry.insert("username".into(), toml::Value::String(own.username.clone()));
            toml::Value::Table(entry)
        })
        .collect();
    let path = fox_toml(company, id)?;
    let text = crate::read_regular(&path).unwrap_or_default();
    let text = with_table_value(&one_line_list(&text, "sign_ins"), "browser", "sign_ins", toml::Value::Array(list));
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Asks the user about a password step on a page: `password` (fill a saved sign-in, when "Ask me
/// each time" is on) or `signin` (no sign-in is saved: the user signs in themselves in the bot's
/// tab). Like [`gate`], an approval is used once, and a recent Deny refuses.
pub fn ask_password(company: &Path, request: &Request) -> Result<Gate, String> {
    let host = match host_of(&request.url) {
        Ok(host) if !host.is_empty() => host,
        Ok(_) => return Ok(Gate::Refused("There is no sign-in on a blank page.".into())),
        Err(why) => return Ok(Gate::Refused(why)),
    };
    let now = time::now_secs();
    let since = now.saturating_sub(DECLINED_SECS);
    let detail: String = request.detail.chars().filter(|c| !c.is_control()).take(200).collect();
    // A password approval is for one account: its detail names the username.
    let asked = |step: &BrowserStep| step.action == request.action && (request.action == "signin" || step.detail == detail);
    let mine: Vec<_> = browser_approvals(company, &request.fox, request.task.as_deref(), &host)
        .into_iter()
        .filter(|(_, step)| asked(step))
        .collect();
    // A sign-in often ends on another site (a login page sends you back): one just approved
    // counts wherever the page is now.
    let just = now.saturating_sub(SIGNED_IN_SECS);
    let moved = || {
        fox_approvals(company, &request.fox, request.task.as_deref()).into_iter().find(|(item, step)| {
            request.action == "signin" && asked(step) && item.allows() && !step.used && decided_since(item, just)
        })
    };
    let approved = mine.iter().find(|(item, step)| item.allows() && !step.used).cloned().or_else(moved);
    if let Some((item, _)) = approved {
        approval::mark_used(&item)?;
        return Ok(Gate::Go { approval: Some(item.n) });
    }
    if let Some((item, _)) = mine.iter().rev().find(|(item, _)| item.waiting(now)) {
        return Ok(Gate::Waiting(Box::new(item.clone())));
    }
    let declined = mine.iter().rev().find(|(item, _)| {
        matches!(item.status, Status::Declined | Status::ChangesRequested) && decided_since(item, since)
    });
    if let Some((item, _)) = declined {
        let note = item.decision_note.as_deref().map(|note| format!(": {note}")).unwrap_or_default();
        return Ok(Gate::Refused(format!("The user declined this in approval #{}{note}", item.n)));
    }
    let (whose, who) = if request.fox == GOD { ("your session's", "your session") } else { ("the bot's", "the bot") };
    let (title, summary, on_approval) = if request.action == "signin" {
        (
            format!("Sign in to {host}"),
            format!("{host} asks for a password Loomfox doesn't have. Sign in yourself in {whose} Browser tab."),
            format!("Approve once you have signed in: {who} goes on from there."),
        )
    } else {
        (
            format!("Fill the saved password on {host}"),
            format!("{}. \"Ask me each time a password is filled\" is on.", request.detail),
            format!("Loomfox types the saved sign-in into the page once. {} never sees the password.", if request.fox == GOD { "Your session" } else { "The bot" }),
        )
    };
    let made = approval::create(
        company,
        &NewApproval {
            kind: Kind::Browser,
            title,
            summary,
            on_approval,
            requested_by: request.fox.clone(),
            project: request.project.clone(),
            task: request.task.clone(),
            browser: Some(BrowserStep {
                fox: request.fox.clone(),
                action: request.action.clone(),
                host: host.clone(),
                url: request.url.chars().filter(|c| !c.is_control()).take(2000).collect(),
                detail,
                used: false,
            }),
            ..NewApproval::default()
        },
    )?;
    Ok(Gate::Waiting(Box::new(made)))
}

fn write_sites(company: &Path, id: &str, sites: &[Site]) -> Result<(), String> {
    let list = sites
        .iter()
        .map(|site| {
            let mut entry = toml::Table::new();
            entry.insert("host".into(), toml::Value::String(site.host.clone()));
            entry.insert("access".into(), toml::Value::String(site.access.key().into()));
            toml::Value::Table(entry)
        })
        .collect();
    let path = fox_toml(company, id)?;
    let text = crate::read_regular(&path).unwrap_or_default();
    let text = with_table_value(&one_line_list(&text, "sites"), "browser", "sites", toml::Value::Array(list));
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// `text` with a `key = [` list in `[browser]` that spans several lines cut to its first line,
/// so writing the new list replaces all of it.
fn one_line_list(text: &str, key: &str) -> String {
    // Brackets outside strings and comments.
    let brackets = |line: &str| -> i32 {
        let (mut depth, mut quote) = (0, None);
        for c in line.chars() {
            match (quote, c) {
                (Some(q), _) if c == q => quote = None,
                (Some(_), _) => {},
                (None, '"' | '\'') => quote = Some(c),
                (None, '#') => break,
                (None, '[') => depth += 1,
                (None, ']') => depth -= 1,
                _ => {},
            }
        }
        depth
    };
    let mut out = Vec::new();
    let (mut in_browser, mut depth) = (false, 0);
    for line in text.lines() {
        if depth > 0 {
            depth += brackets(line);
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            in_browser = trimmed.trim_end() == "[browser]";
        } else if in_browser && trimmed.split_once('=').is_some_and(|(name, _)| name.trim() == key) {
            depth = brackets(line);
        }
        out.push(line);
    }
    let mut out = out.join("\n");
    out.push('\n');
    out
}

/// Adds a site (allowed), or sets an existing one back to allowed. Returns its host.
pub fn add_site(company: &Path, id: &str, input: &str) -> Result<String, String> {
    let host = normalize_host(input)?;
    set_site(company, id, &host, Policy::Own)?;
    Ok(host)
}

/// Sets how a site is treated, adding it when it isn't listed.
pub fn set_site(company: &Path, id: &str, host: &str, access: Policy) -> Result<(), String> {
    let host = normalize_host(host)?;
    let mut sites = browser(company, id)?.sites;
    match sites.iter_mut().find(|site| site.host == host) {
        Some(site) => site.access = access,
        None => sites.push(Site { host, access }),
    }
    write_sites(company, id, &sites)
}

/// "Always on this site": worker `id` takes action `key` on `site` from now on without asking,
/// unless the site or the action is set to Never. Paying always asks, so it is refused. Only the
/// user calls this, from a browser approval they answer; nothing calls it on its own.
pub fn always_on_site(company: &Path, id: &str, site: &str, key: &str) -> Result<(), String> {
    let action = ACTIONS.iter().find(|action| action.key == key).ok_or_else(|| format!("Unknown browser action {key}."))?;
    if !action.can_be_own {
        return Err(format!("{} always asks. It can't be allowed for good.", action.label));
    }
    let host = normalize_host(site)?;
    let mut always = browser(company, id)?.always;
    if always.iter().any(|own| own.host == host && own.action == key) {
        return Ok(());
    }
    always.push(Always { host, action: key.to_string() });
    let list = always
        .iter()
        .map(|always| {
            let mut entry = toml::Table::new();
            entry.insert("host".into(), toml::Value::String(always.host.clone()));
            entry.insert("action".into(), toml::Value::String(always.action.clone()));
            toml::Value::Table(entry)
        })
        .collect();
    let path = fox_toml(company, id)?;
    let text = crate::read_regular(&path).unwrap_or_default();
    let text = with_table_value(&one_line_list(&text, "always"), "browser", "always", toml::Value::Array(list));
    crate::write_atomic(&path, text.as_bytes()).map_err(|error| format!("{}: {error}", path.display()))
}

/// Takes a site off the list; it is then treated like any other site.
pub fn remove_site(company: &Path, id: &str, host: &str) -> Result<(), String> {
    let mut sites = browser(company, id)?.sites;
    sites.retain(|site| site.host != host);
    write_sites(company, id, &sites)
}

/// How sites that aren't listed are treated: `Ask` or `Never`.
pub fn set_other_sites(company: &Path, id: &str, policy: Policy) -> Result<(), String> {
    if policy == Policy::Own {
        return Err("Sites you haven't listed can't be opened without asking.".into());
    }
    set_table_value(&fox_toml(company, id)?, "browser", "other_sites", toml::Value::String(policy.key().into()))
}

/// Sets what the worker does about action `key`.
pub fn set_action(company: &Path, id: &str, key: &str, policy: Policy) -> Result<(), String> {
    let action = ACTIONS.iter().find(|action| action.key == key).ok_or_else(|| format!("Unknown browser action {key}."))?;
    if policy == Policy::Own && !action.can_be_own {
        return Err(format!("{} always asks. It can't be set to On its own.", action.label));
    }
    set_table_value(&fox_toml(company, id)?, "browser.actions", key, toml::Value::String(policy.key().into()))
}

/// "Ask me each time a password is filled".
pub fn set_ask_each_password(company: &Path, id: &str, on: bool) -> Result<(), String> {
    set_table_value(&fox_toml(company, id)?, "browser", "ask_each_password", toml::Value::Boolean(on))
}

/// "Pause when a page asks for a password Loomfox doesn't have".
pub fn set_pause_for_password(company: &Path, id: &str, on: bool) -> Result<(), String> {
    set_table_value(&fox_toml(company, id)?, "browser", "pause_for_password", toml::Value::Boolean(on))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fox::{NewFox, create_fox};

    fn company() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("acme");
        std::fs::create_dir_all(company.join("foxes")).unwrap();
        create_fox(&company, &NewFox { name: "rae".into(), role: "researcher".into(), ..NewFox::default() }).unwrap();
        (dir, company)
    }

    #[test]
    fn a_new_worker_reads_and_clicks_but_asks_before_sending_paying_or_downloading() {
        let (_dir, co) = company();
        let rules = browser(&co, "rae").unwrap();
        assert_eq!(rules, Browser::default());
        assert_eq!(rules.action("read"), Some(Policy::Own));
        assert_eq!(rules.action("fill"), Some(Policy::Own));
        for key in ["send", "pay", "download"] {
            assert_eq!(rules.action(key), Some(Policy::Ask), "{key}");
        }
        assert_eq!(rules.site("anything.example.com"), Policy::Ask);
        assert!(rules.pause_for_password);
        assert!(!rules.ask_each_password);
    }

    #[test]
    fn rules_save_to_fox_toml_and_keep_the_rest_of_it() {
        let (_dir, co) = company();
        let path = co.join("foxes/rae/fox.toml");
        let before = std::fs::read_to_string(&path).unwrap();
        set_action(&co, "rae", "download", Policy::Never).unwrap();
        set_action(&co, "rae", "send", Policy::Own).unwrap();
        set_other_sites(&co, "rae", Policy::Never).unwrap();
        set_ask_each_password(&co, "rae", true).unwrap();
        set_pause_for_password(&co, "rae", false).unwrap();
        assert_eq!(add_site(&co, "rae", "https://www.KilnSupply.example.com/electric-kilns?x=1").unwrap(), "kilnsupply.example.com");
        set_site(&co, "rae", "clayworks.example.com", Policy::Ask).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for line in before.lines().filter(|line| !line.trim().is_empty()) {
            assert!(text.contains(line), "lost {line:?} in {text}");
        }
        let rules = browser(&co, "rae").unwrap();
        assert_eq!(rules.action("download"), Some(Policy::Never));
        assert_eq!(rules.action("send"), Some(Policy::Own));
        assert_eq!(rules.other_sites, Policy::Never);
        assert!(rules.ask_each_password && !rules.pause_for_password);
        assert_eq!(rules.site("kilnsupply.example.com"), Policy::Own);
        assert_eq!(rules.site("clayworks.example.com"), Policy::Ask);
        assert_eq!(rules.site("elsewhere.example.com"), Policy::Never);
        remove_site(&co, "rae", "kilnsupply.example.com").unwrap();
        let rules = browser(&co, "rae").unwrap();
        assert_eq!(rules.sites, vec![Site { host: "clayworks.example.com".into(), access: Policy::Ask }]);
    }

    #[test]
    fn a_site_list_written_over_several_lines_is_replaced_whole() {
        let (_dir, co) = company();
        let path = co.join("foxes/rae/fox.toml");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("\n[browser]\nsites = [ # [sic\n  { host = \"a.example.com\", access = \"own\" }, # [old\n  { host = \"b.example.com\", access = \"ask\" },\n]\nother_sites = \"never\"\n");
        std::fs::write(&path, text).unwrap();
        set_site(&co, "rae", "c.example.com", Policy::Never).unwrap();
        let rules = browser(&co, "rae").unwrap();
        let hosts: Vec<_> = rules.sites.iter().map(|site| site.host.as_str()).collect();
        assert_eq!(hosts, ["a.example.com", "b.example.com", "c.example.com"]);
        assert_eq!(rules.other_sites, Policy::Never);
        assert!(crate::worker::settings(&co, "rae").is_ok());
    }

    #[test]
    fn paying_always_asks_and_unlisted_sites_never_open_on_their_own() {
        let (_dir, co) = company();
        assert!(set_action(&co, "rae", "pay", Policy::Own).is_err());
        assert!(set_other_sites(&co, "rae", Policy::Own).is_err());
        assert!(set_action(&co, "rae", "teleport", Policy::Ask).is_err());
        // Even when the file says so by hand.
        let path = co.join("foxes/rae/fox.toml");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("\n[browser]\nother_sites = \"own\"\n\n[browser.actions]\npay = \"own\"\n");
        std::fs::write(&path, text).unwrap();
        let rules = browser(&co, "rae").unwrap();
        assert_eq!(rules.action("pay"), Some(Policy::Ask));
        assert_eq!(rules.other_sites, Policy::Ask);
    }

    #[test]
    fn a_site_is_a_host() {
        assert_eq!(normalize_host("example.com").unwrap(), "example.com");
        assert_eq!(normalize_host(" http://user@Shop.Example.com:8080/a ").unwrap(), "shop.example.com");
        assert_eq!(normalize_host("example.com/?next=https://other.example.net/").unwrap(), "example.com");
        assert_eq!(normalize_host("http://localhost:3000/app").unwrap(), "localhost");
        assert_eq!(normalize_host("http://[::1]:8080/").unwrap(), "[::1]");
        assert_eq!(normalize_host("[0:0:0:0:0:0:0:1]").unwrap(), "[::1]");
        assert_eq!(normalize_host("127.0.0.1:5173").unwrap(), "127.0.0.1");
        for bad in ["", "intranet", "not a site", "-bad.example.com", "https://", "a..b", "[nope]"] {
            assert!(normalize_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_listed_site_covers_its_subdomains_and_the_most_specific_entry_wins() {
        let rules = Browser {
            sites: vec![
                Site { host: "example.com".into(), access: Policy::Own },
                Site { host: "pay.example.com".into(), access: Policy::Never },
                Site { host: "127.0.0.1".into(), access: Policy::Own },
            ],
            ..Browser::default()
        };
        assert_eq!(rules.site("example.com"), Policy::Own);
        assert_eq!(rules.site("www.example.com"), Policy::Own);
        assert_eq!(rules.site("shop.example.com"), Policy::Own);
        assert_eq!(rules.site("pay.example.com"), Policy::Never);
        assert_eq!(rules.site("a.pay.example.com"), Policy::Never);
        assert_eq!(rules.site("notexample.com"), Policy::Ask);
        assert_eq!(rules.site("10.127.0.0.1"), Policy::Ask);
    }

    #[test]
    fn check_combines_the_site_and_the_action() {
        let rules = Browser {
            sites: vec![
                Site { host: "allowed.example.com".into(), access: Policy::Own },
                Site { host: "blocked.example.com".into(), access: Policy::Never },
            ],
            ..Browser::default()
        };
        assert_eq!(rules.check("allowed.example.com", "read"), Verdict::Go);
        assert_eq!(rules.check("allowed.example.com", "send"), Verdict::Ask { site: false, action: true });
        assert_eq!(rules.check("other.example.com", "read"), Verdict::Ask { site: true, action: false });
        assert_eq!(rules.check("other.example.com", "pay"), Verdict::Ask { site: true, action: true });
        assert!(matches!(rules.check("blocked.example.com", "read"), Verdict::Refuse(_)));
        assert!(matches!(rules.check("allowed.example.com", "teleport"), Verdict::Refuse(_)));
        let never = Browser { actions: vec![Policy::Never; ACTIONS.len()], ..rules };
        assert!(matches!(never.check("allowed.example.com", "read"), Verdict::Refuse(_)));
    }

    #[test]
    fn steps_follow_an_action_and_only_web_pages_have_a_site() {
        assert_eq!(action_for("open"), Some("read"));
        assert_eq!(action_for("send"), Some("send"));
        assert_eq!(action_for("teleport"), None);
        for (_, action) in STEPS {
            assert!(ACTIONS.iter().any(|known| known.key == *action), "{action}");
        }
        assert_eq!(host_of("https://www.Example.com/a?b=1").unwrap(), "example.com");
        assert_eq!(host_of("about:blank").unwrap(), "");
        assert_eq!(host_of("https://Bücher.example/a").unwrap(), "xn--bcher-kva.example");
        assert_eq!(host_of("http://localhost:3000/").unwrap(), "localhost");
        assert_eq!(host_of("http://[::1]:8080/").unwrap(), "[::1]");
        assert!(host_of("https://example.com:99999/").is_err());
        assert!(host_of("https://exa mple.com/").is_err());
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "vscode://x", "example.com"] {
            assert!(host_of(bad).is_err(), "{bad}");
        }
    }

    fn request(action: &str, url: &str) -> Request {
        Request {
            fox: "rae".into(),
            action: action.into(),
            url: url.into(),
            detail: "Click \u{201c}Request a quote\u{201d}".into(),
            task: Some("3".into()),
            project: None,
        }
    }

    #[test]
    fn a_step_that_asks_files_one_approval_and_goes_once_it_is_approved() {
        let (_dir, co) = company();
        add_site(&co, "rae", "kilnsupply.example.com").unwrap();
        let send = request("send", "https://kilnsupply.example.com/quote");
        assert_eq!(gate(&co, &request("read", "https://kilnsupply.example.com/")).unwrap(), Gate::Go { approval: None });
        let Gate::Waiting(asked) = gate(&co, &send).unwrap() else { panic!("expected an approval") };
        assert_eq!(asked.kind, Kind::Browser);
        assert_eq!(asked.title, "Send a form on kilnsupply.example.com");
        assert_eq!(asked.requested_by, "rae");
        assert_eq!(asked.task.as_deref(), Some("3"));
        let step = asked.browser.clone().unwrap();
        assert_eq!((step.action.as_str(), step.host.as_str(), step.used), ("send", "kilnsupply.example.com", false));
        // Asking again points at the same approval.
        assert_eq!(gate(&co, &send).unwrap(), Gate::Waiting(asked.clone()));
        assert_eq!(approval::list(&co).len(), 1);
        approval::decide(&co, &asked, Status::Approved, None, None).unwrap();
        assert_eq!(gate(&co, &send).unwrap(), Gate::Go { approval: Some(asked.n) });
        assert!(approval::get(&co, "1").unwrap().browser.unwrap().used);
        // One approval is one step: the next send asks again.
        let Gate::Waiting(again) = gate(&co, &send).unwrap() else { panic!("expected a new approval") };
        assert_eq!(again.n, 2);
        // Another task's approval doesn't count.
        let other = Request { task: Some("4".into()), ..send.clone() };
        assert!(matches!(gate(&co, &other).unwrap(), Gate::Waiting(item) if item.n == 3));
    }

    #[test]
    fn an_approved_step_on_a_site_that_asks_first_is_one_step_and_a_declined_one_is_not_asked_again() {
        let (_dir, co) = company();
        let open = request("read", "https://clayworks.example.com/");
        let Gate::Waiting(asked) = gate(&co, &open).unwrap() else { panic!("expected an approval") };
        assert_eq!(asked.title, "Open clayworks.example.com");
        assert!(asked.summary.contains("isn't on this bot's allowed sites"));
        assert_eq!(asked.on_approval, "The bot takes this one step.");
        approval::decide(&co, &asked, Status::Approved, None, None).unwrap();
        assert_eq!(gate(&co, &open).unwrap(), Gate::Go { approval: Some(asked.n) });
        // Allow once: the next step there asks again, whatever its action.
        let Gate::Waiting(again) = gate(&co, &open).unwrap() else { panic!("expected a new approval") };
        assert_ne!(again.n, asked.n);
        let Gate::Waiting(click) = gate(&co, &request("click", "https://shop.clayworks.example.com/")).unwrap() else { panic!("expected an approval") };
        assert!(click.n > again.n);
        // A step that waits on something else (a password approval) gives its approval back.
        approval::decide(&co, &click, Status::Approved, None, None).unwrap();
        let click_request = request("click", "https://shop.clayworks.example.com/");
        assert_eq!(gate(&co, &click_request).unwrap(), Gate::Go { approval: Some(click.n) });
        approval::give_back(&approval::get(&co, &click.n.to_string()).unwrap()).unwrap();
        assert_eq!(gate(&co, &click_request).unwrap(), Gate::Go { approval: Some(click.n) });
        // Its pages stay on the site it was approved on, unless reading pages asks or is blocked.
        assert!(approval_opens(&co, "rae", "https://shop.clayworks.example.com/next"));
        set_action(&co, "rae", "read", Policy::Ask).unwrap();
        assert!(!approval_opens(&co, "rae", "https://shop.clayworks.example.com/next"));
        set_action(&co, "rae", "read", Policy::Never).unwrap();
        assert!(!approval_opens(&co, "rae", "https://shop.clayworks.example.com/next"));
        set_action(&co, "rae", "read", Policy::Own).unwrap();

        let elsewhere = request("read", "https://elsewhere.example.com/");
        let Gate::Waiting(asked) = gate(&co, &elsewhere).unwrap() else { panic!("expected an approval") };
        approval::decide(&co, &asked, Status::Declined, Some("Not that shop."), None).unwrap();
        let Gate::Refused(why) = gate(&co, &elsewhere).unwrap() else { panic!("expected a refusal") };
        assert!(why.contains(&format!("#{}", asked.n)) && why.contains("Not that shop."), "{why}");
        // Other actions on a declined site are refused too.
        assert!(matches!(gate(&co, &request("click", "https://elsewhere.example.com/")).unwrap(), Gate::Refused(_)));
    }

    #[test]
    fn always_on_this_site_lets_one_action_on_one_site_go_and_never_covers_paying() {
        let (_dir, co) = company();
        add_site(&co, "rae", "kilnsupply.example.com").unwrap();
        let send = request("send", "https://www.kilnsupply.example.com/quote");
        assert!(matches!(gate(&co, &send).unwrap(), Gate::Waiting(_)));
        always_on_site(&co, "rae", "https://www.kilnsupply.example.com/quote", "send").unwrap();
        always_on_site(&co, "rae", "kilnsupply.example.com", "send").unwrap();
        let rules = browser(&co, "rae").unwrap();
        assert_eq!(rules.always, vec![Always { host: "kilnsupply.example.com".into(), action: "send".into() }]);
        assert_eq!(gate(&co, &send).unwrap(), Gate::Go { approval: None });
        // Only that action, only that site (not its subdomains).
        assert!(matches!(gate(&co, &request("download", "https://kilnsupply.example.com/a.pdf")).unwrap(), Gate::Waiting(_)));
        assert!(matches!(gate(&co, &request("send", "https://shop.kilnsupply.example.com/")).unwrap(), Gate::Waiting(_)));
        assert!(matches!(gate(&co, &request("send", "https://clayworks.example.com/")).unwrap(), Gate::Waiting(_)));
        // Paying always asks, and Never still wins.
        assert!(always_on_site(&co, "rae", "kilnsupply.example.com", "pay").is_err());
        assert!(always_on_site(&co, "rae", "kilnsupply.example.com", "teleport").is_err());
        set_action(&co, "rae", "send", Policy::Never).unwrap();
        assert!(matches!(gate(&co, &send).unwrap(), Gate::Refused(_)));
        // Other browser settings keep the list.
        add_site(&co, "rae", "clayworks.example.com").unwrap();
        assert_eq!(browser(&co, "rae").unwrap().always.len(), 1);
    }

    #[test]
    fn blocked_sites_never_actions_and_other_schemes_are_refused_without_asking() {
        let (_dir, co) = company();
        set_site(&co, "rae", "blocked.example.com", Policy::Never).unwrap();
        set_action(&co, "rae", "download", Policy::Never).unwrap();
        add_site(&co, "rae", "ok.example.com").unwrap();
        for request in [
            request("read", "https://blocked.example.com/"),
            request("download", "https://ok.example.com/file.zip"),
            request("read", "file:///etc/passwd"),
            request("teleport", "https://ok.example.com/"),
        ] {
            assert!(matches!(gate(&co, &request).unwrap(), Gate::Refused(_)), "{request:?}");
        }
        assert!(approval::list(&co).is_empty());
        assert_eq!(gate(&co, &request("read", "about:blank")).unwrap(), Gate::Go { approval: None });
    }

    #[test]
    fn you_browse_under_your_own_rules_log_and_approvals_in_the_you_folder() {
        let (_dir, co) = company();
        assert_eq!(browser(&co, GOD).unwrap(), Browser::default(), "you start with the bots' defaults");
        assert!(!co.join("you").exists(), "reading your rules makes nothing");
        add_site(&co, GOD, "kilnsupply.example.com").unwrap();
        assert!(co.join("you/browser.toml").is_file());
        assert!(browser(&co, "rae").unwrap().sites.is_empty(), "your rules are yours alone");
        let mine = |action: &str, url: &str| Request { fox: GOD.into(), ..request(action, url) };
        assert_eq!(gate(&co, &mine("read", "https://kilnsupply.example.com/")).unwrap(), Gate::Go { approval: None });
        let Gate::Waiting(item) = gate(&co, &mine("send", "https://kilnsupply.example.com/quote")).unwrap() else { panic!("asks you") };
        assert_eq!(item.requested_by, GOD);
        assert_eq!(item.browser.as_ref().map(|step| step.fox.as_str()), Some(GOD));
        assert_eq!(approval::requester_words(&item.requested_by).as_deref(), Some("You"));
        // A bot's step on the same site doesn't use your approval.
        assert!(matches!(gate(&co, &request("send", "https://kilnsupply.example.com/quote")).unwrap(), Gate::Waiting(other) if other.n != item.n));
        let step = Step {
            ts: "2026-12-10T12:00:00Z".into(),
            step: "open".into(),
            action: "read".into(),
            url: "https://kilnsupply.example.com/".into(),
            detail: String::new(),
            task: Some("3".into()),
            project: Some("kiln".into()),
            outcome: Outcome::Done,
            approval: None,
            note: String::new(),
        };
        log_step(&co, GOD, &step).unwrap();
        assert!(co.join("you/browser.jsonl").is_file());
        assert!(steps(&co, "rae", None).is_empty());
        assert_eq!(task_steps(&co, "kiln", "3").into_iter().map(|(who, _)| who).collect::<Vec<_>>(), vec![GOD.to_string()]);
        assert!(last_steps(&co).contains_key(GOD));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_you_folder_is_refused() {
        let (dir, co) = company();
        std::os::unix::fs::symlink(dir.path(), co.join("you")).unwrap();
        assert!(add_site(&co, GOD, "example.com").is_err());
        assert!(log_step(&co, GOD, &Step {
            ts: String::new(),
            step: "open".into(),
            action: "read".into(),
            url: String::new(),
            detail: String::new(),
            task: None,
            project: None,
            outcome: Outcome::Done,
            approval: None,
            note: String::new(),
        })
        .is_err());
    }

    #[test]
    fn steps_are_logged_per_worker_and_read_per_task() {
        let (_dir, co) = company();
        let step = |task: &str, outcome| Step {
            ts: "2026-12-10T12:00:00Z".into(),
            step: "open".into(),
            action: "read".into(),
            url: "https://example.com/".into(),
            detail: String::new(),
            task: Some(task.into()),
            project: None,
            outcome,
            approval: None,
            note: String::new(),
        };
        log_step(&co, "rae", &step("3", Outcome::Done)).unwrap();
        log_step(&co, "rae", &step("4", Outcome::Refused)).unwrap();
        assert_eq!(steps(&co, "rae", None).len(), 2);
        assert_eq!(steps(&co, "rae", Some("4")), vec![step("4", Outcome::Refused)]);
        assert!(steps(&co, "nobody", None).is_empty());
    }

    #[test]
    fn a_step_follows_what_its_element_does() {
        let element = |tag: &str, kind: &str, label: &str, href: &str| Element {
            tag: tag.into(),
            kind: kind.into(),
            label: label.into(),
            href: href.into(),
            ..Element::default()
        };
        let link = element("a", "", "Pricing", "https://example.com/pricing");
        assert_eq!(step_action("click", Some(&link)), Ok("click"));
        assert_eq!(step_action("click", None), Ok("click"));
        let submit = Element { submit: true, ..element("button", "submit", "Request a quote", "") };
        assert_eq!(step_action("click", Some(&submit)), Ok("send"));
        assert_eq!(step_action("send", Some(&submit)), Ok("send"));
        for label in ["Pay now", "Buy it", "Place order", "Checkout", "Complete purchase"] {
            let button = Element { submit: true, ..element("button", "submit", label, "") };
            assert_eq!(step_action("click", Some(&button)), Ok("pay"), "{label}");
            assert_eq!(step_action("send", Some(&button)), Ok("pay"), "{label}");
        }
        assert_eq!(step_action("click", Some(&element("button", "", "PayPal help", ""))), Ok("click"));
        assert_eq!(step_action("click", Some(&element("a", "", "Get the app", "https://x.example.com/app.dmg?v=2"))), Ok("download"));
        let marked = Element { download: true, ..link.clone() };
        assert_eq!(step_action("click", Some(&marked)), Ok("download"));
        // A download that also says buy is still a payment.
        assert_eq!(step_action("download", Some(&element("a", "", "Buy and download", "/a.zip"))), Ok("pay"));
        let password = element("input", "password", "Password", "");
        assert!(step_action("fill", Some(&password)).is_err());
        assert_eq!(step_action("click", Some(&password)), Ok("click"));
        assert_eq!(step_action("fill", Some(&element("input", "email", "Email", ""))), Ok("fill"));
        assert!(step_action("teleport", None).is_err());
    }

    #[test]
    fn a_page_goes_on_its_own_only_where_the_bot_may_read_without_asking() {
        let (_dir, co) = company();
        add_site(&co, "rae", "shop.example.com").unwrap();
        set_site(&co, "rae", "blocked.example.com", Policy::Never).unwrap();
        assert!(may_go(&co, "rae", "https://shop.example.com/kilns"));
        assert!(may_go(&co, "rae", "about:blank"));
        assert!(may_go(&co, "rae", "data:text/html,hi"));
        assert!(!may_go(&co, "rae", "https://blocked.example.com/"));
        assert!(!may_go(&co, "rae", "file:///etc/passwd"));
        assert!(!may_go(&co, "rae", "https://other.example.com/"));
        // Letting it open a site once doesn't let later links go there.
        let Gate::Waiting(asked) = gate(&co, &request("read", "https://other.example.com/")).unwrap() else { panic!() };
        approval::decide(&co, &asked, Status::Approved, None, None).unwrap();
        assert!(!may_go(&co, "rae", "https://other.example.com/page"));
        // When reading itself asks, no page goes anywhere on its own.
        set_action(&co, "rae", "read", Policy::Ask).unwrap();
        assert!(!may_go(&co, "rae", "https://shop.example.com/kilns"));
    }

    #[test]
    fn a_tasks_steps_come_from_every_worker_in_order() {
        let (_dir, co) = company();
        create_fox(&co, &NewFox { name: "ivo".into(), role: "researcher".into(), ..NewFox::default() }).unwrap();
        let step = |ts: &str, task: &str, url: &str| Step {
            ts: ts.into(),
            step: "open".into(),
            action: "read".into(),
            url: url.into(),
            detail: String::new(),
            task: Some(task.into()),
            project: Some("kiln".into()),
            outcome: Outcome::Done,
            approval: None,
            note: String::new(),
        };
        log_step(&co, "rae", &step("2026-01-02T10:00:00Z", "3-quote", "https://a.example/")).unwrap();
        log_step(&co, "ivo", &step("2026-01-02T09:00:00Z", "3-quote", "https://b.example/")).unwrap();
        log_step(&co, "ivo", &step("2026-01-02T11:00:00Z", "4-other", "https://c.example/")).unwrap();
        let elsewhere = Step { project: Some("shop".into()), ..step("2026-01-02T08:00:00Z", "3-quote", "https://d.example/") };
        log_step(&co, "rae", &elsewhere).unwrap();
        let unplaced = Step { project: None, ..step("2026-01-02T07:00:00Z", "3-quote", "https://e.example/") };
        log_step(&co, "rae", &unplaced).unwrap();
        let mine: Vec<(String, String)> =
            task_steps(&co, "kiln", "3-quote").into_iter().map(|(fox, step)| (fox, step.url)).collect();
        assert_eq!(
            mine,
            [("ivo".to_string(), "https://b.example/".to_string()), ("rae".to_string(), "https://a.example/".to_string())]
        );
        let last = last_steps(&co);
        assert_eq!(last.get("ivo"), crate::time::parse_rfc3339("2026-01-02T11:00:00Z").as_ref());
        assert_eq!(last.get("rae"), crate::time::parse_rfc3339("2026-01-02T10:00:00Z").as_ref());
    }

    #[test]
    fn a_sign_in_keeps_its_password_in_the_keychain_not_in_fox_toml() {
        let (_dir, co) = company();
        assert!(add_sign_in(&co, "rae", "kiln.example.com", "", "pw").is_err());
        assert!(add_sign_in(&co, "rae", "kiln.example.com", "ren", "").is_err());
        assert_eq!(add_sign_in(&co, "rae", "https://www.Example.com/login", "ren@example.com", "s3cret \"x\"").unwrap(), "example.com");
        let toml = std::fs::read_to_string(co.join("foxes/rae/fox.toml")).unwrap();
        assert!(toml.contains("ren@example.com") && !toml.contains("s3cret"), "{toml}");

        let rules = browser(&co, "rae").unwrap();
        let saved = SignIn { host: "example.com".into(), username: "ren@example.com".into() };
        assert_eq!(rules.sign_ins, std::slice::from_ref(&saved));
        assert_eq!(sign_in_for(&rules, "shop.example.com", None), Some(saved.clone()));
        assert_eq!(sign_in_for(&rules, "www.example.com", None), Some(saved.clone()));
        assert_eq!(sign_in_for(&rules, "badexample.com", None), None);
        add_sign_in(&co, "rae", "example.com", "ops@example.com", "other").unwrap();
        let rules = browser(&co, "rae").unwrap();
        assert_eq!(sign_in_for(&rules, "example.com", None), Some(saved.clone()));
        let ops = sign_in_for(&rules, "example.com", Some("ops@example.com")).unwrap();
        assert_eq!(password(&co, "rae", &ops).unwrap().as_deref(), Some("other"));
        assert_eq!(sign_in_for(&rules, "example.com", Some("nobody")), None);
        remove_sign_in(&co, "rae", "example.com", "ops@example.com").unwrap();
        assert_eq!(password(&co, "rae", &saved).unwrap().as_deref(), Some("s3cret \"x\""));

        remove_sign_in(&co, "rae", "example.com", "ren@example.com").unwrap();
        assert!(browser(&co, "rae").unwrap().sign_ins.is_empty());
        assert_eq!(password(&co, "rae", &saved).unwrap(), None);
    }

    #[test]
    fn a_password_step_asks_once_and_is_refused_after_a_deny() {
        let (_dir, co) = company();
        let request = Request {
            fox: "rae".into(),
            action: "signin".into(),
            url: "https://kiln.example.com/login".into(),
            detail: "Sign in".into(),
            task: Some("3".into()),
            project: Some("kiln".into()),
        };
        let Gate::Waiting(item) = ask_password(&co, &request).unwrap() else { panic!("asks first") };
        assert_eq!(item.title, "Sign in to kiln.example.com");
        assert!(matches!(ask_password(&co, &request).unwrap(), Gate::Waiting(again) if again.n == item.n));
        approval::decide(&co, &item, Status::Approved, None, None).unwrap();
        assert_eq!(ask_password(&co, &request).unwrap(), Gate::Go { approval: Some(item.n) });
        let Gate::Waiting(next) = ask_password(&co, &request).unwrap() else { panic!("an approval is used once") };
        approval::decide(&co, &next, Status::Declined, None, None).unwrap();
        assert!(matches!(ask_password(&co, &request).unwrap(), Gate::Refused(_)));
        // Signed in on the login site, the page lands on the shop.
        let shop = Request { url: "https://shop.example.org/".into(), task: Some("4".into()), ..request.clone() };
        let Gate::Waiting(login) = ask_password(&co, &Request { task: Some("4".into()), ..request.clone() }).unwrap() else {
            panic!("asks first")
        };
        approval::decide(&co, &login, Status::Approved, None, None).unwrap();
        assert_eq!(ask_password(&co, &shop).unwrap(), Gate::Go { approval: Some(login.n) });
        // A sign-in another site waits for, or that the user declined, isn't this site's.
        let Gate::Waiting(shop_ask) = ask_password(&co, &shop).unwrap() else { panic!("asks again") };
        approval::decide(&co, &shop_ask, Status::Declined, None, None).unwrap();
        let other = Request { url: "https://mail.example.net/".into(), ..shop.clone() };
        assert!(matches!(ask_password(&co, &other).unwrap(), Gate::Waiting(item) if item.n != shop_ask.n));
        // A fill approval is a different question from a sign-in one.
        let fill = Request { action: "password".into(), detail: "Fill the saved sign-in for ren".into(), ..request };
        let Gate::Waiting(ren) = ask_password(&co, &fill).unwrap() else { panic!("asks before a fill") };
        approval::decide(&co, &ren, Status::Approved, None, None).unwrap();
        // Approving ren's password doesn't fill another account's.
        let other = Request { detail: "Fill the saved sign-in for ivo".into(), ..fill.clone() };
        assert!(matches!(ask_password(&co, &other).unwrap(), Gate::Waiting(item) if item.n != ren.n));
        assert_eq!(ask_password(&co, &fill).unwrap(), Gate::Go { approval: Some(ren.n) });
    }
}
