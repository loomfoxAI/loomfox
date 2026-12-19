//! What a bot may do from a chat answer (a DM, or a channel post): make tasks (and start them
//! when you asked), and open the Hire page, the Fire confirm or the Make lead picker for you to
//! finish. Every bot gets the same words in its prompt ([`section`]) and the same checks here.
//!
//! The answer ends with one block fenced as ` ```loomfox-action `, holding one JSON object:
//!
//! ```text
//! {"tasks": [{"title": "…", "brief": "…", "assignee": "mira", "project": "website",
//!             "waits_for": [0], "start": true}],
//!  "hire": {"name": "…", "role": "…", "reports_to": "reed", "brief": "…"},
//!  "fire": {"bot": "ren", "successor": "mira"},
//!  "lead": {"bot": "mira"}}
//! ```
//!
//! The JSON is model output: unknown keys are refused, every id must be one of this company's
//! (an assignee hired and not paused), texts are cut to size, at most [`MAX_TASKS`] tasks, and
//! a task waits only for tasks before it. Nothing in it is ever run as a command. Hire, fire and
//! lead only open a page; the user's press does the rest.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Company;

/// The fence the block is marked with.
pub const FENCE: &str = "loomfox-action";
/// The most tasks one answer may make.
pub const MAX_TASKS: usize = 5;
const MAX_TITLE: usize = 120;
const MAX_BRIEF: usize = 4000;
const MAX_NAME: usize = 60;
const MAX_ROLE: usize = 80;

/// Who and what an answer may name: the company's bots and projects, and the bot answering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roster {
    pub company: String,
    /// The bot answering (its id): "me" and an empty assignee mean it.
    pub me: String,
    pub bots: Vec<RosterBot>,
    /// Project ids, the usual one first.
    pub projects: Vec<String>,
    /// Whether `me` is the company's lead ([`crate::channel::pick_lead`]): it turns work it is
    /// asked for into tasks for the right bots; every other bot does the work itself.
    pub lead: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RosterBot {
    pub id: String,
    pub name: String,
    pub role: String,
    /// Hired and not paused: it may be given a task.
    pub available: bool,
}

impl Roster {
    /// `company`'s bots (pending ones left out) and projects, as bot `me` answers.
    pub fn of(company: &Company, me: &str) -> Roster {
        let bots = company
            .foxes()
            .into_iter()
            .filter(|fox| !fox.pending)
            .map(|fox| RosterBot { available: fox.paused_reason.is_none(), id: fox.id, name: fox.name, role: fox.role.unwrap_or_default() })
            .collect();
        let mut projects: Vec<_> = company.projects().into_iter().filter(|project| !project.hidden).collect();
        projects.sort_by(|a, b| a.id.cmp(&b.id));
        let foxes = company.foxes();
        let leads: Vec<crate::channel::LeadBot> =
            foxes.iter().map(|fox| crate::channel::LeadBot { id: &fox.id, role: fox.role.as_deref(), reports_to: &fox.reports_to, pending: fox.pending }).collect();
        let lead = crate::channel::pick_lead(None, crate::org::company_lead(&company.path).as_deref(), &leads) == Some(me);
        Roster { company: company.name.clone(), me: me.to_string(), bots, projects: projects.into_iter().map(|project| project.id).collect(), lead }
    }

    fn bot(&self, id: &str) -> Option<&RosterBot> {
        let id = id.trim();
        let id = if id.is_empty() || id.eq_ignore_ascii_case("me") { self.me.as_str() } else { id };
        self.bots.iter().find(|bot| bot.id == id || bot.name.eq_ignore_ascii_case(id))
    }
}

/// The words every bot's chat prompt carries: what it may do, and how to ask for it.
pub fn section(roster: &Roster) -> String {
    let bots: Vec<String> = roster
        .bots
        .iter()
        .map(|bot| {
            let you = if bot.id == roster.me { ", you" } else { "" };
            let paused = if bot.available { "" } else { ", paused" };
            if bot.role.is_empty() { format!("{} ({}{you}{paused})", bot.id, bot.name) } else { format!("{} ({}, {}{you}{paused})", bot.id, bot.name, bot.role) }
        })
        .collect();
    let list = |items: &[String]| if items.is_empty() { "(none)".to_string() } else { items.join(", ") };
    let role = if roster.lead {
        format!(
            "You lead {}. When the user asks for work, break it into tasks for the right bots (yourself included when it \
             fits) and make them with the block below; they start when the user asks to start them. You may still answer \
             questions directly.",
            roster.company
        )
    } else {
        "Do the work yourself and reply with the result. Make tasks only when the user asks for a task or for work by \
         another bot."
            .to_string()
    };
    format!(
        "{role}\n\
         A workflow is only for work the user wants repeated on a schedule, or when they ask for one. \
         To hire, fire or change the lead, you open the page for it and the user confirms there. Never say you can't \
         make a task, hire, fire or change the lead: ask for it with the block below.\n\
         To act, end your answer with one block fenced as ```{FENCE} holding one JSON object with any of these keys:\n\
         - \"tasks\": up to {MAX_TASKS} of {{\"title\", \"brief\", \"assignee\" (a bot id: the bot the user named, or your own id when \
           it is for you), \"project\" (a project id; leave it out for the first), \"waits_for\" (the indexes of earlier tasks \
           in this list it waits for), \"start\" (true only when the user asked to start it)}}\n\
         - \"hire\": {{\"name\", \"role\", \"reports_to\" (a bot id, or \"you\" for the user), \"brief\"}}: opens the Hire page filled in\n\
         - \"fire\": {{\"bot\" (a bot id), \"successor\" (a bot id, or null)}}: opens the Fire confirm\n\
         - \"lead\": {{\"bot\" (a bot id)}}: opens Make lead, to make that bot the company's lead\n\
         Use only these keys and ids, and only when the user asked for it. The app does what the block asks (or holds \
         it) and shows how it went in its own card, so never say it is done, made, started or opened. A task starts only \
         when the user presses Start on that card, unless the user's own message asked to start it now (then set \"start\"). \
         Never promise to start, run or do a task yourself (\"I'll start both\", \"starting now\"): say what you asked for \
         (\"I've asked for two tasks: …\") and, when it isn't started, \"Press Start when you're ready.\" \
         Bots of {company} (id, then name and role): {bots}. \
         Projects: {projects}.",
        company = roster.company,
        bots = list(&bots),
        projects = list(&roster.projects),
    )
}

/// The prompt section for bot `me` of the company in folder `company`.
pub fn section_for(company: &Path, me: &str) -> String {
    Company::open(company).map(|company| section(&Roster::of(&company, me))).unwrap_or_default()
}

/// One task an answer asks for, checked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskAsk {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
    pub assignee: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_for: Vec<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
}

/// What an answer asks for, checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Tasks { tasks: Vec<TaskAsk> },
    Hire { name: String, role: String, reports_to: Option<String>, brief: String },
    Fire { bot: String, successor: Option<String> },
    Lead { bot: String },
}

/// Where an action takes the user: the app opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opens {
    /// The Hire page, filled in.
    Hire { name: String, role: String, reports_to: Option<String>, brief: String },
    /// The Fire confirm for `bot`, `successor` picked.
    Fire { bot: String, successor: Option<String> },
    /// Make lead, for `bot`.
    Lead { bot: String },
}

impl Action {
    /// The page or sheet the action opens; None for tasks (they are made, not opened).
    pub fn opens(&self) -> Option<Opens> {
        match self.clone() {
            Action::Tasks { .. } => None,
            Action::Hire { name, role, reports_to, brief } => Some(Opens::Hire { name, role, reports_to, brief }),
            Action::Fire { bot, successor } => Some(Opens::Fire { bot, successor }),
            Action::Lead { bot } => Some(Opens::Lead { bot }),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawActions {
    #[serde(default)]
    tasks: Option<Vec<RawTask>>,
    #[serde(default)]
    hire: Option<RawHire>,
    #[serde(default)]
    fire: Option<RawFire>,
    #[serde(default)]
    lead: Option<RawLead>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTask {
    title: String,
    #[serde(default)]
    brief: String,
    #[serde(default)]
    assignee: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    waits_for: Vec<usize>,
    #[serde(default)]
    start: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHire {
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    reports_to: Option<String>,
    #[serde(default)]
    brief: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFire {
    bot: String,
    #[serde(default)]
    successor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLead {
    bot: String,
}

/// `text` on one line at most `max` characters, control characters out.
fn clean(text: &str, max: usize) -> String {
    let flat: String = text.chars().map(|ch| if ch.is_control() && ch != '\n' { ' ' } else { ch }).collect();
    flat.trim().chars().take(max).collect::<String>().trim().to_string()
}

/// Reads and checks an answer's block (`json`) against `roster`. Any fault refuses the whole
/// block (its reason, in words for the chat), so nothing half-runs.
pub fn parse(json: &str, roster: &Roster) -> Result<Vec<Action>, String> {
    let raw: RawActions = serde_json::from_str(json.trim()).map_err(|error| format!("the action block didn't read ({error})"))?;
    let mut out = Vec::new();
    let hired = |id: &str, what: &str| -> Result<String, String> {
        roster.bot(id).map(|bot| bot.id.clone()).ok_or_else(|| format!("{what} \"{}\" isn't a bot of {}", clean(id, 40), roster.company))
    };
    if let Some(tasks) = raw.tasks {
        if tasks.is_empty() {
            return Err("the action block lists no tasks".into());
        }
        if tasks.len() > MAX_TASKS {
            return Err(format!("an answer makes at most {MAX_TASKS} tasks"));
        }
        let mut asks = Vec::new();
        for (ix, task) in tasks.into_iter().enumerate() {
            let title = clean(task.title.lines().next().unwrap_or_default(), MAX_TITLE);
            if title.is_empty() {
                return Err("a task needs a title".into());
            }
            let assignee = hired(&task.assignee, "the assignee")?;
            if !roster.bot(&assignee).is_some_and(|bot| bot.available) {
                return Err(format!("{assignee} is paused and can't take a task"));
            }
            let project = match task.project.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
                Some(id) => roster.projects.iter().find(|project| *project == id).cloned().ok_or_else(|| format!("\"{}\" isn't a project of {}", clean(id, 40), roster.company))?,
                None => roster.projects.first().cloned().ok_or_else(|| format!("{} has no project to make a task in", roster.company))?,
            };
            if let Some(bad) = task.waits_for.iter().find(|n| **n >= ix) {
                return Err(format!("task {} can only wait for a task before it, not {bad}", ix + 1));
            }
            let mut waits_for = task.waits_for;
            waits_for.sort_unstable();
            waits_for.dedup();
            asks.push(TaskAsk { title, brief: clean(&task.brief, MAX_BRIEF), assignee, project, waits_for, start: task.start });
        }
        out.push(Action::Tasks { tasks: asks });
    }
    if let Some(hire) = raw.hire {
        let name = clean(&hire.name, MAX_NAME);
        if name.is_empty() {
            return Err("a hire needs a name".into());
        }
        let reports_to = match hire.reports_to.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            None => None,
            Some(id) if id.eq_ignore_ascii_case("you") || id == crate::fox::GOD => Some(crate::fox::GOD.to_string()),
            Some(id) => Some(hired(id, "reports_to")?),
        };
        out.push(Action::Hire { name, role: clean(&hire.role, MAX_ROLE), reports_to, brief: clean(&hire.brief, MAX_BRIEF) });
    }
    if let Some(fire) = raw.fire {
        let bot = hired(&fire.bot, "the bot to fire")?;
        let successor = match fire.successor.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            None => None,
            Some(id) => Some(hired(id, "the successor")?).filter(|successor| *successor != bot),
        };
        out.push(Action::Fire { bot, successor });
    }
    if let Some(lead) = raw.lead {
        out.push(Action::Lead { bot: hired(&lead.bot, "the new lead")? });
    }
    if out.is_empty() {
        return Err("the action block asks for nothing".into());
    }
    Ok(out)
}

/// `text` without its action block, and the block's JSON when there is one.
pub fn split(text: &str) -> (String, Option<String>) {
    let open = format!("```{FENCE}");
    let Some(at) = text.find(&open) else { return (text.to_string(), None) };
    let rest = &text[at + open.len()..];
    let (json, after) = match rest.find("```") {
        Some(end) => (&rest[..end], &rest[end + 3..]),
        None => (rest, ""),
    };
    let kept = format!("{}{}", text[..at].trim_end(), if after.trim().is_empty() { String::new() } else { format!("\n\n{}", after.trim()) });
    (kept.trim().to_string(), Some(json.trim().to_string()))
}

/// The block a bot's final message ends with ([`crate::run_trace::final_said`]), when it ended
/// its turn with the block instead of sending it in its reply. Only a block that is the
/// message's very end: its fence opens at the start of a line, outside any other fenced text,
/// and closes on the message's last line. Anything else (a block quoted mid-message, inside
/// another fence, or left open) is none.
pub fn trailing_block(said: &str) -> Option<String> {
    let open = format!("```{FENCE}");
    let lines: Vec<&str> = said.trim_end().lines().collect();
    // Where each fenced text opens and closes, outside the others.
    let mut fenced: Option<usize> = None;
    let mut last: Option<(usize, usize)> = None;
    for (ix, line) in lines.iter().enumerate() {
        if !line.trim_start().starts_with("```") {
            continue;
        }
        match fenced {
            None => fenced = Some(ix),
            Some(at) if line.trim() == "```" => {
                last = Some((at, ix));
                fenced = None;
            },
            Some(_) => {},
        }
    }
    let (at, end) = last.filter(|_| fenced.is_none())?;
    (end + 1 == lines.len() && lines[at].trim_end() == open).then(|| lines[at + 1..end].join("\n").trim().to_string())
}

/// What a block taken from a bot's final message ([`trailing_block`]) asks for. It is text the
/// bot didn't send, so nothing is made or started by itself: tasks are only proposed (made when
/// you press Make, started when you press Start), and only where [`act`] would make or propose
/// them; hire, fire and lead open their page or sheet for you to finish, as from a reply. A
/// block that doesn't read is none (no card for it).
pub fn propose(company: &Path, me: &str, json: Option<&str>, asked: &str) -> Option<Acted> {
    let open = Company::open(company)?;
    let roster = Roster::of(&open, me);
    let actions = parse(json?, &roster).ok()?;
    let mut acted = Acted::default();
    for action in actions {
        match action {
            Action::Tasks { tasks } if asks_for_tasks(asked, &roster) || roster.lead => {
                acted.proposed = tasks.into_iter().map(|task| TaskAsk { start: false, ..task }).collect()
            },
            Action::Tasks { .. } => {},
            other => acted.opens.push(other),
        }
    }
    (acted != Acted::default()).then_some(acted)
}

/// Whether your message asks to start the work now, not only to plan it: "start", "begin",
/// "kick off", "go ahead", "get going", "do it now", "run it".
pub fn asks_to_start(text: &str) -> bool {
    // Quoted text and code are someone else's words, not yours; quotes that don't balance
    // can't be read, so they hold.
    let Some(own) = unquoted(text) else { return false };
    // A question ("should we start?") only asks.
    if own.contains('?') {
        return false;
    }
    // Every apostrophe is one ('’ʼ＇, and ‘ inside a word), so "don’t" is "don't".
    let lower: String = own.to_lowercase().chars().map(|ch| if matches!(ch, '\u{2019}' | '\u{2018}' | '\u{02BC}' | '\u{FF07}' | '\u{0060}' | '\u{00B4}') { '\'' } else { ch }).collect();
    let words: Vec<&str> = lower.split(|ch: char| !(ch.is_alphanumeric() || ch == '\'')).filter(|word| !word.is_empty()).collect();
    // Any negation or condition ("don't", "if", "once", "after", "unless") fails closed: you
    // get the Start button instead.
    const HOLD: &[&str] = &[
        "not", "no", "don't", "dont", "do't", "never", "without", "wait", "later", "hold", "if", "once", "after", "unless", "until", "when", "whenever", "before",
        "maybe", "perhaps", "can", "will", "shall", "could", "would", "should", "might", "can't", "cannot", "won't", "shouldn't", "isn't", "haven't",
    ];
    // Split forms too ("don t", "shouldn t"): an apostrophe some keyboard made into a space.
    const STEMS: &[&str] = &["don", "won", "can", "shouldn", "wouldn", "couldn", "isn", "aren", "wasn", "weren", "didn", "doesn", "hasn", "haven", "hadn", "mustn", "needn", "ain"];
    let split = words.windows(2).any(|pair| pair[1] == "t" && STEMS.contains(&pair[0]));
    if split || words.iter().any(|word| HOLD.contains(word) || word.ends_with("n't")) {
        return false;
    }
    let line = format!(" {} ", words.join(" "));
    let starts = ["start", "start it", "start them", "begin", "kick off", "kick it off", "go ahead", "get going", "run it", "get started", "get to work"];
    starts.iter().any(|word| line.contains(&format!(" {word} ")))
}

/// `text` without what is quoted ("…", “…”, '…' and ‘…’ where a word starts) or in code
/// (`…`), or None when the quotes don't balance. An apostrophe inside a word (don't, don’t,
/// o‘clock) is kept and never closes a quote.
fn unquoted(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut close: Option<char> = None;
    for (ix, &ch) in chars.iter().enumerate() {
        let before = ix.checked_sub(1).map(|i| chars[i]);
        let after = chars.get(ix + 1).copied();
        let in_word = before.is_some_and(char::is_alphanumeric);
        let between = in_word && after.is_some_and(char::is_alphanumeric);
        match close {
            // An apostrophe between two letters doesn't end a single quote.
            Some(end) if ch == end && !(between && matches!(end, '\'' | '\u{2019}')) => close = None,
            Some(_) => {},
            None => match ch {
                '"' => close = Some('"'),
                '`' => close = Some('`'),
                '\u{201C}' => close = Some('\u{201D}'),
                '\'' if !in_word => close = Some('\''),
                '\u{2018}' if !in_word => close = Some('\u{2019}'),
                // A closing mark with nothing open is a quote we can't read.
                '\u{201D}' => return None,
                '\u{2019}' if !in_word => return None,
                _ => out.push(ch),
            },
        }
    }
    close.is_none().then_some(out)
}

/// Whether your message asks for tasks: it says so ("make it a task", "track this", "assign
/// this to Mira", "start a task"), or asks for work by another bot of the roster ("have Theo
/// do it", "Mira and then Theo"). Asking to start alone doesn't count: "go ahead and fix it"
/// is work for the bot you asked.
pub fn asks_for_tasks(text: &str, roster: &Roster) -> bool {
    let own = unquoted(text).unwrap_or_else(|| text.to_string()).to_lowercase();
    let words: Vec<&str> = own.split(|ch: char| !ch.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let line = format!(" {} ", words.join(" "));
    let said = words.iter().any(|word| matches!(*word, "task" | "tasks" | "todo" | "todos" | "assign" | "assigned" | "delegate"))
        || [" track this ", " track it ", " track that ", " ticket "].iter().any(|phrase| line.contains(phrase));
    let other = roster
        .bots
        .iter()
        .filter(|bot| bot.id != roster.me)
        .any(|bot| words.iter().any(|word| *word == bot.id.to_lowercase() || *word == bot.name.to_lowercase()));
    said || other
}

/// What became of one task an answer asked for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Made {
    pub title: String,
    /// Its brief, as the bot wrote it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
    pub assignee: String,
    pub project: String,
    /// Its id (KTS-12), once made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The ids of the tasks it waits for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_for: Vec<String>,
    /// The run started on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u32>,
    /// It is to start (you asked), and hasn't yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_start: bool,
    /// Why it wasn't made, or didn't start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Makes `asks` in `company`, by you, each waiting for the ones it names (made first). A task
/// that fails leaves the ones after it that wait for it unmade. `start` says you asked to start:
/// then a task marked start with nothing to wait for is left `to_start`, for the app to start
/// through the guarded path.
pub fn make_tasks(company: &Company, by: &str, asks: &[TaskAsk], start: bool) -> Vec<Made> {
    let projects = company.projects();
    let mut made: Vec<Made> = Vec::new();
    for ask in asks {
        let mut out = Made { title: ask.title.clone(), brief: ask.brief.clone(), assignee: ask.assignee.clone(), project: ask.project.clone(), ..Made::default() };
        let deps: Option<Vec<String>> = ask.waits_for.iter().map(|n| made.get(*n).and_then(|before| before.id.clone())).collect();
        let Some(deps) = deps else {
            out.error = Some("a task it waits for wasn't made".into());
            made.push(out);
            continue;
        };
        let Some(project) = projects.iter().find(|project| project.id == ask.project) else {
            out.error = Some(format!("there is no project {}", ask.project));
            made.push(out);
            continue;
        };
        let new = crate::task::NewTask {
            title: ask.title.clone(),
            body: ask.brief.clone(),
            fox: Some(ask.assignee.clone()),
            deps: deps.clone(),
            // The bot that proposed it is its origin; you are who asked (the start's `by`).
            by: Some(by.to_string()),
            ..crate::task::NewTask::default()
        };
        match crate::task::create(project, &new) {
            Ok(task) => {
                out.id = Some(task.id.clone().unwrap_or(task.key));
                out.to_start = start && ask.start && deps.is_empty();
                out.waits_for = deps;
            },
            Err(error) => out.error = Some(error),
        }
        made.push(out);
    }
    made
}

/// What an answer's block came to, kept with the answer so a reload never runs it again:
/// tasks made (and which are to start), tasks only proposed (made when you press Make them),
/// the pages it opened, or why the block was refused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Acted {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<Made>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed: Vec<TaskAsk>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opens: Vec<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Carries out the block `json` of bot `me`'s answer in the company in folder `company`, where
/// `asked` is your message it answers: tasks are made when you asked for tasks (and marked to
/// start when you asked to start them), else only proposed; hire, fire and lead are kept for the
/// app to open. None without a block.
pub fn act(company: &Path, me: &str, json: Option<&str>, asked: &str) -> Option<Acted> {
    let json = json?;
    let Some(open) = Company::open(company) else { return Some(Acted { error: Some("the company is gone".into()), ..Acted::default() }) };
    let actions = match parse(json, &Roster::of(&open, me)) {
        Ok(actions) => actions,
        Err(why) => return Some(Acted { error: Some(why), ..Acted::default() }),
    };
    let roster = Roster::of(&open, me);
    let mut acted = Acted::default();
    for action in actions {
        match action {
            // Asked for tasks (or work by another bot), or the lead asked for work: made.
            Action::Tasks { tasks } if asks_for_tasks(asked, &roster) || (roster.lead && !asked.contains('?')) => {
                acted.made = make_tasks(&open, me, &tasks, asks_to_start(asked))
            },
            // The lead talking it over: proposed, made when you press Make.
            Action::Tasks { tasks } if roster.lead => acted.proposed = tasks,
            // Any other bot does the work itself: nothing to show.
            Action::Tasks { .. } => {},
            other => acted.opens.push(other),
        }
    }
    (acted != Acted::default()).then_some(acted)
}

/// One line of a chat's ledger (`acted.jsonl` beside its messages): tasks made from a proposal
/// you pressed Make on (`turn` names the answer), or a task's start (its run, or why not).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    made: Vec<Made>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// What a run's reply (by `turn`) came to, acted on by the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    acted: Option<Acted>,
    /// The task's text as you approved it to start ([`snapshot`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approved: Option<String>,
    /// The task's live title and brief, when they no longer matched the card: shown instead,
    /// and Start pressed again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live: Option<(String, String)>,
}

/// A task's title and brief as one hash (FNV-1a): what a Start press approved.
pub fn snapshot(title: &str, brief: &str) -> String {
    let hash = title.bytes().chain([0]).chain(brief.bytes()).fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// A chat's ledger, read: proposals made (by the answer they came from) and starts (by task id).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ledger {
    pub made: std::collections::HashMap<String, Vec<Made>>,
    pub starts: std::collections::HashMap<String, Result<u32, String>>,
    /// The snapshot each started task was approved with, by task id.
    pub approved: std::collections::HashMap<String, String>,
    /// A task's live title and brief, when they changed after the card showed them, by id.
    pub live: std::collections::HashMap<String, (String, String)>,
    /// What each reply a bot's run sent came to, by its turn.
    pub acted: std::collections::HashMap<String, Acted>,
}

/// Where a chat's ledger is kept: the app's own state folder (`LOOMFOX_STATE_DIR`), keyed by
/// the company's folder and the chat (`dm-reed`, `ch-general`), never a folder a bot works in,
/// so nothing a bot writes can mark a task started or made.
pub fn ledger_dir(company: &Path, chat: &str) -> Option<std::path::PathBuf> {
    // FNV-1a: stable across runs, unlike the std hasher.
    let hash = company.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    let chat: String = chat.chars().map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch } else { '_' }).collect();
    Some(crate::git::state_file("chat-actions")?.join(format!("{hash:016x}")).join(chat))
}

impl Ledger {
    pub fn read(dir: &Path) -> Ledger {
        let mut ledger = Ledger::default();
        let text = crate::read_regular(&dir.join("acted.jsonl")).unwrap_or_default();
        for entry in text.lines().filter_map(|line| serde_json::from_str::<Entry>(line).ok()) {
            if let (Some(turn), Some(acted)) = (&entry.turn, entry.acted) {
                ledger.acted.insert(turn.clone(), acted);
            } else if let Some(turn) = entry.turn {
                ledger.made.insert(turn, entry.made);
            } else if let Some(task) = entry.task {
                if let Some(live) = entry.live {
                    ledger.live.insert(task, live);
                    continue;
                }
                if let Some(approved) = entry.approved {
                    ledger.approved.insert(task.clone(), approved);
                }
                ledger.starts.insert(task, entry.run.ok_or_else(|| entry.error.unwrap_or_default()));
            }
        }
        ledger
    }

    /// The title and brief the card shows for `made`: the live text once it changed, else as made.
    pub fn shown(&self, made: &Made) -> (String, String) {
        made.id.as_ref().and_then(|id| self.live.get(id)).cloned().unwrap_or_else(|| (made.title.clone(), made.brief.clone()))
    }

    /// The tasks answer `turn` made: at once, or from its proposal once you pressed Make.
    pub fn made_for<'a>(&'a self, turn: &str, acted: &'a Acted) -> &'a [Made] {
        if acted.made.is_empty() { self.made.get(turn).map(Vec::as_slice).unwrap_or_default() } else { &acted.made }
    }
}

fn record(dir: &Path, entry: &Entry) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut line = serde_json::to_string(entry).map_err(|error| error.to_string())?;
    line.push('\n');
    crate::fs::append_line(&dir.join("acted.jsonl"), line.as_bytes()).map_err(|error| error.to_string())
}

/// Keeps what the reply `turn` a bot's run sent came to.
pub fn record_acted(dir: &Path, turn: &str, acted: &Acted) -> Result<(), String> {
    record(dir, &Entry { turn: Some(turn.to_string()), acted: Some(acted.clone()), ..Entry::default() })
}

/// Keeps the tasks made from answer `turn`'s proposal.
pub fn record_made(dir: &Path, turn: &str, made: &[Made]) -> Result<(), String> {
    record(dir, &Entry { turn: Some(turn.to_string()), made: made.to_vec(), ..Entry::default() })
}

/// Keeps how starting task `task` went, and the snapshot of the text you approved.
pub fn record_start(dir: &Path, task: &str, approved: Option<&str>, started: &Result<u32, String>) -> Result<(), String> {
    let (run, error) = match started {
        Ok(n) => (Some(*n), None),
        Err(why) => (None, Some(why.clone())),
    };
    record(dir, &Entry { task: Some(task.to_string()), run, error, approved: approved.map(str::to_string), ..Entry::default() })
}

/// Keeps task `task`'s live title and brief, which no longer match what the card showed: the
/// card shows them next, and Start must be pressed again.
pub fn record_live(dir: &Path, task: &str, title: &str, brief: &str) -> Result<(), String> {
    record(dir, &Entry { task: Some(task.to_string()), live: Some((title.to_string(), brief.to_string())), ..Entry::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company(dir: &Path, name: &str, bots: &[(&str, &str, &str)]) -> Company {
        let path = dir.join(name.to_lowercase().replace(' ', "_"));
        std::fs::create_dir_all(path.join("projects/website")).unwrap();
        std::fs::write(path.join("company.toml"), format!("name = \"{name}\"\n")).unwrap();
        std::fs::write(path.join("projects/website/project.toml"), "name = \"website\"\nkind = \"folder\"\n").unwrap();
        for (id, display, role) in bots {
            let fox = path.join("foxes").join(id);
            std::fs::create_dir_all(&fox).unwrap();
            let paused = if role.ends_with("(paused)") { "paused_reason = \"manual\"\n" } else { "" };
            std::fs::write(fox.join("fox.toml"), format!("name = \"{display}\"\nrole = \"{}\"\nreports_to = \"GOD\"\n{paused}", role.trim_end_matches(" (paused)"))).unwrap();
        }
        Company::open(&path).unwrap()
    }

    fn kitsune(dir: &Path) -> Company {
        company(dir, "Kitsune Studio", &[("reed", "Reed", "ceo"), ("mira", "Mira", "frontend"), ("ren", "Ren", "backend (paused)")])
    }

    #[test]
    fn a_block_is_split_off_and_read() {
        let text = "Done: two tasks.\n```loomfox-action\n{\"tasks\": [{\"title\": \"Hero\", \"assignee\": \"mira\"}]}\n```\n";
        let (kept, json) = split(text);
        assert_eq!(kept, "Done: two tasks.");
        let tmp = tempfile::tempdir().unwrap();
        let roster = Roster::of(&kitsune(tmp.path()), "reed");
        let actions = parse(&json.unwrap(), &roster).unwrap();
        assert_eq!(actions, vec![Action::Tasks { tasks: vec![TaskAsk { title: "Hero".into(), assignee: "mira".into(), project: "website".into(), ..TaskAsk::default() }] }]);
        assert_eq!(split("No block here."), ("No block here.".to_string(), None));
    }

    #[test]
    fn malformed_or_unknown_fields_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = Roster::of(&kitsune(tmp.path()), "reed");
        assert!(parse("{not json", &roster).is_err());
        assert!(parse(r#"{"shell": "rm -rf /"}"#, &roster).unwrap_err().contains("didn't read"));
        assert!(parse(r#"{"tasks": [{"title": "A", "assignee": "mira", "command": "ls"}]}"#, &roster).is_err());
        assert!(parse(r#"{"fire": {"bot": "ren", "now": true}}"#, &roster).is_err());
        assert!(parse(r#"{}"#, &roster).unwrap_err().contains("nothing"));
        assert!(parse(r#"{"tasks": []}"#, &roster).is_err());
        let six = (0..6).map(|n| format!(r#"{{"title": "T{n}", "assignee": "mira"}}"#)).collect::<Vec<_>>().join(",");
        assert!(parse(&format!(r#"{{"tasks": [{six}]}}"#), &roster).unwrap_err().contains("at most 5"));
        assert!(parse(r#"{"tasks": [{"title": "  ", "assignee": "mira"}]}"#, &roster).is_err());
        // Titles and briefs are cut to size.
        let long = "x".repeat(500);
        let Action::Tasks { tasks } = &parse(&format!(r#"{{"tasks": [{{"title": "{long}", "brief": "{long}", "assignee": "mira"}}]}}"#), &roster).unwrap()[0] else { panic!() };
        assert_eq!(tasks[0].title.chars().count(), MAX_TITLE);
    }

    #[test]
    fn an_assignee_must_be_a_hired_unpaused_bot_of_this_company() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = Roster::of(&kitsune(tmp.path()), "reed");
        let other = company(tmp.path(), "Acme", &[("otto", "Otto", "ceo")]);
        assert!(Company::open(&other.path).is_some());
        assert!(parse(r#"{"tasks": [{"title": "A", "assignee": "otto"}]}"#, &roster).unwrap_err().contains("isn't a bot of Kitsune Studio"));
        assert!(parse(r#"{"tasks": [{"title": "A", "assignee": "ren"}]}"#, &roster).unwrap_err().contains("paused"));
        assert!(parse(r#"{"tasks": [{"title": "A", "assignee": "mira", "project": "acme-site"}]}"#, &roster).unwrap_err().contains("isn't a project"));
        // "For Mira" goes to Mira (by id or name); "for yourself" (me, or no assignee) to the bot answering.
        let assignee = |json: &str, me: &str| match &parse(json, &Roster { me: me.into(), ..roster.clone() }).unwrap()[0] {
            Action::Tasks { tasks } => tasks[0].assignee.clone(),
            _ => unreachable!(),
        };
        assert_eq!(assignee(r#"{"tasks": [{"title": "A", "assignee": "Mira"}]}"#, "reed"), "mira");
        assert_eq!(assignee(r#"{"tasks": [{"title": "A", "assignee": "me"}]}"#, "mira"), "mira");
        assert_eq!(assignee(r#"{"tasks": [{"title": "A"}]}"#, "reed"), "reed");
    }

    #[test]
    fn tasks_wait_only_for_earlier_ones_and_are_made_with_their_deps() {
        let tmp = tempfile::tempdir().unwrap();
        let company = kitsune(tmp.path());
        let roster = Roster::of(&company, "reed");
        assert!(parse(r#"{"tasks": [{"title": "A", "assignee": "mira", "waits_for": [0]}]}"#, &roster).is_err(), "no task waits for itself");
        assert!(parse(r#"{"tasks": [{"title": "A", "assignee": "mira", "waits_for": [1]}, {"title": "B", "assignee": "mira"}]}"#, &roster).is_err());
        let json = r#"{"tasks": [{"title": "Design", "assignee": "mira", "start": true}, {"title": "Build", "brief": "After the design.", "assignee": "reed", "waits_for": [0], "start": true}]}"#;
        let Action::Tasks { tasks } = parse(json, &roster).unwrap().remove(0) else { panic!() };
        let made = make_tasks(&company, "reed", &tasks, true);
        assert_eq!(made.len(), 2);
        let first = made[0].id.clone().unwrap();
        assert!(made[0].to_start, "asked to start, waits for nothing");
        assert_eq!(made[1].waits_for, vec![first.clone()]);
        assert!(!made[1].to_start, "it waits for the first");
        let listed = crate::task::list(&company.projects()[0], &[], &|id: &str| id.to_string());
        let build = listed.iter().find(|task| task.title == "Build").unwrap();
        assert_eq!(build.deps, vec![first]);
        assert_eq!(build.fox.as_deref(), Some("reed"));
        // Not asked to start: made, not started.
        let made = make_tasks(&company, "reed", &tasks[..1], false);
        assert!(!made[0].to_start && made[0].id.is_some());
    }

    #[test]
    fn hire_fire_and_lead_open_their_pages() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = Roster::of(&kitsune(tmp.path()), "reed");
        let opens = |json: &str| parse(json, &roster).map(|actions| actions[0].opens());
        assert_eq!(
            opens(r#"{"hire": {"name": "Wren", "role": "backend", "reports_to": "reed", "brief": "APIs"}}"#),
            Ok(Some(Opens::Hire { name: "Wren".into(), role: "backend".into(), reports_to: Some("reed".into()), brief: "APIs".into() }))
        );
        assert_eq!(opens(r#"{"hire": {"name": "Wren", "reports_to": "you"}}"#).unwrap(), Some(Opens::Hire { name: "Wren".into(), role: String::new(), reports_to: Some(crate::fox::GOD.into()), brief: String::new() }));
        assert_eq!(opens(r#"{"fire": {"bot": "reed", "successor": "mira"}}"#), Ok(Some(Opens::Fire { bot: "reed".into(), successor: Some("mira".into()) })));
        assert_eq!(opens(r#"{"fire": {"bot": "ren", "successor": null}}"#), Ok(Some(Opens::Fire { bot: "ren".into(), successor: None })), "a paused bot can be fired");
        assert_eq!(opens(r#"{"lead": {"bot": "Mira"}}"#), Ok(Some(Opens::Lead { bot: "mira".into() })));
        // A bad id is an error in words, not a crash.
        assert!(opens(r#"{"fire": {"bot": "ghost"}}"#).unwrap_err().contains("isn't a bot"));
        assert!(opens(r#"{"fire": {"bot": "reed", "successor": "ghost"}}"#).is_err());
        assert!(opens(r#"{"lead": {"bot": "ghost"}}"#).is_err());
        assert!(opens(r#"{"hire": {"name": "Wren", "reports_to": "ghost"}}"#).is_err());
        assert!(opens(r#"{"hire": {"name": " "}}"#).is_err());
    }

    /// Every bot (any company's lead, or any other bot) gets the same section, naming itself.
    #[test]
    fn every_bot_gets_the_actions() {
        let tmp = tempfile::tempdir().unwrap();
        let kitsune = kitsune(tmp.path());
        let acme = company(tmp.path(), "Acme", &[("otto", "Otto", "chief of staff"), ("ines", "Ines", "designer")]);
        for (company, me) in [(&kitsune, "reed"), (&kitsune, "mira"), (&acme, "otto"), (&acme, "ines")] {
            let text = section_for(&company.path, me);
            for word in ["```loomfox-action", "\"tasks\"", "\"hire\"", "\"fire\"", "\"lead\"", "Never say you can't"] {
                assert!(text.contains(word), "{me}: {word}\n{text}");
            }
            assert!(text.contains(&format!("{me} (")) && text.contains(", you"), "{text}");
            assert!(!text.contains("no tools"), "{text}");
            // The bot never claims a start the app didn't make: only Start, or the user's own ask, starts.
            for word in ["A task starts only when the user presses Start", "Never promise to start", "I've asked for", "Press Start when you're ready."] {
                assert!(text.contains(word), "{me}: {word}\n{text}");
            }
        }
        assert!(section_for(&kitsune.path, "reed").contains("ren (Ren, backend, paused)"));
    }

    /// The lead turns work into tasks; every other bot does the work itself and makes tasks
    /// only when asked for one, or for work by another bot.
    #[test]
    fn the_lead_makes_tasks_and_every_other_bot_does_the_work() {
        let tmp = tempfile::tempdir().unwrap();
        let company = company(tmp.path(), "Kitsune Studio", &[("reed", "Reed", "ceo"), ("mira", "Mira", "frontend"), ("theo", "Theo", "design")]);
        let lead = section_for(&company.path, "reed");
        let mira = section_for(&company.path, "mira");
        assert!(lead.contains("break it into tasks for the right bots"), "{lead}");
        assert!(mira.contains("Do the work yourself and reply with the result. Make tasks only when the user asks for a task or for work by another bot."), "{mira}");
        assert!(!mira.contains("break it into tasks"), "{mira}");
        for text in [&lead, &mira] {
            assert!(!text.contains("One-off work becomes tasks") && !text.contains("no tools"), "{text}");
        }

        let research = r#"{"tasks": [{"title": "Research onboarding drop-off", "assignee": "mira"}]}"#;
        // The CEO given "research X": a task, made.
        let acted = act(&company.path, "reed", Some(research), "research why people drop off in onboarding").unwrap();
        assert_eq!(acted.made.len(), 1);
        assert!(!acted.made[0].to_start, "not asked to start");
        // Mira given the same: she does it herself; a task block is dropped, nothing shown.
        assert_eq!(act(&company.path, "mira", Some(research), "research why people drop off in onboarding"), None);
        assert_eq!(act(&company.path, "mira", Some(research), "Find out why the login fails"), None);

        // Asked for a task: made, and started on a plain imperative.
        let mine = r#"{"tasks": [{"title": "Fix the login", "assignee": "mira", "start": true}]}"#;
        let acted = act(&company.path, "mira", Some(mine), "Make this a task for Mira and start it").unwrap();
        assert!(acted.made[0].id.is_some() && acted.made[0].to_start);

        // Work by other bots: two tasks, the second waiting for the first; "after" holds the start.
        let chain = r#"{"tasks": [{"title": "Lay out the page", "assignee": "mira", "start": true}, {"title": "Sketch it", "assignee": "theo", "waits_for": [0], "start": true}]}"#;
        let acted = act(&company.path, "mira", Some(chain), "Have Theo sketch it after Mira").unwrap();
        assert_eq!(acted.made.len(), 2);
        assert_eq!(acted.made[1].waits_for, vec![acted.made[0].id.clone().unwrap()]);
        assert!(acted.made.iter().all(|made| !made.to_start), "{:?}", acted.made);
        let project = &company.projects()[0];
        let sketch = crate::task::get(project, &[], acted.made[1].id.as_deref().unwrap()).unwrap();
        assert_eq!((sketch.fox.as_deref(), sketch.deps.clone()), (Some("theo"), vec![acted.made[0].id.clone().unwrap()]));
    }

    #[test]
    fn what_asks_to_start() {
        assert!(asks_to_start("make a task, and start the task"));
        assert!(asks_to_start("Go ahead"));
        assert!(!asks_to_start("make a task for Mira"));
        assert!(!asks_to_start("make the tasks but don't start them"));
        assert!(!asks_to_start("startup ideas"));
        let tmp = tempfile::tempdir().unwrap();
        let roster = Roster::of(&kitsune(tmp.path()), "mira");
        assert!(asks_for_tasks("make a task for Mira", &roster));
        assert!(asks_for_tasks("track this", &roster));
        assert!(asks_for_tasks("have Reed look at it", &roster), "work by another bot");
        assert!(!asks_for_tasks("what do you think of the logo?", &roster));
        assert!(!asks_for_tasks("go ahead and fix it", &roster), "work for the bot asked");
        assert!(!asks_for_tasks("Mira, find out why the build fails", &roster), "naming the bot asked isn't another bot");
        // Plain imperatives start.
        for text in ["make a task for Mira and start it", "Kick it off.", "make 2 tasks and get started"] {
            assert!(asks_to_start(text), "{text}");
        }
        // Negations, questions and conditions don't: you get the Start button.
        for text in [
            "don't start it yet",
            "make it, do not start",
            "never start before Monday",
            "should we start?",
            "can you start it",
            "start it?",
            "if the build is green, start it",
            "once Ana replies, start it",
            "start it after the review",
            "start it unless Mira is busy",
            "start it when the designs land",
            "make the task but wait to start",
        ] {
            assert!(!asks_to_start(text), "{text}");
        }
        // Any apostrophe, and split forms, still negate.
        for text in ["don\u{2019}t start them", "you shouldn\u{2019}t start", "don\u{02BC}t start it", "don\u{FF07}t start it", "don t start it", "won t start yet", "shouldn t start"] {
            assert!(!asks_to_start(text), "{text}");
        }
        // Curly quotes: ‘ after a letter is an apostrophe; a quote isn't closed by one inside a
        // word; quotes that don't balance hold.
        assert!(!asks_to_start("don\u{2018}t start it"));
        assert!(asks_to_start("start it at nine o\u{2018}clock sharp"));
        assert!(!asks_to_start("make a task \u{2018}don\u{2019}t start the migration\u{2019}"));
        assert!(!asks_to_start("make a task 'it's fine to start' for Mira"), "the quote runs past it's");
        assert!(!asks_to_start("make a task \u{2018}start the migration and start it"), "unbalanced");
        assert!(!asks_to_start("make \"start it"), "unbalanced");
        assert!(!asks_to_start("start\u{201D} it"), "a stray closing mark");
        assert!(unquoted("say 'it's here' now").as_deref() == Some("say  now"));
        // Start words in quotes or code are someone else's.
        for text in ["make a task titled \"start the migration\"", "add a task: run `start.sh`", "make a task called 'kick off the launch'", "a task “start here”"] {
            assert!(!asks_to_start(text), "{text}");
        }
        // The message the user sent while Reed was drafting: drops the draft, makes, starts.
        let said = "make a task, and start the task";
        assert!(crate::workflow_chat::says_no_workflow(said) && asks_for_tasks(said, &Roster::of(&kitsune(tmp.path()), "reed")) && asks_to_start(said));
    }

    #[test]
    fn a_made_task_comes_from_the_bot_that_proposed_it() {
        let tmp = tempfile::tempdir().unwrap();
        let company = kitsune(tmp.path());
        let json = r#"{"tasks": [{"title": "Hero", "assignee": "mira", "start": true}]}"#;
        let acted = act(&company.path, "reed", Some(json), "make a task, and start the task").unwrap();
        assert!(acted.made[0].to_start);
        let project = &company.projects()[0];
        let task = crate::task::get(project, &[], acted.made[0].id.as_deref().unwrap()).unwrap();
        assert_eq!((task.by.as_deref(), task.fox.as_deref()), (Some("reed"), Some("mira")));
        // A condition keeps it from starting on its own.
        assert!(!act(&company.path, "reed", Some(json), "make a task, start it once Ana replies").unwrap().made[0].to_start);
    }

    /// A bot that ends its turn with the block instead of sending it in its reply: only a block
    /// that ends its final message is read, and it only proposes (nothing made or started) or
    /// opens a page, through the same checks.
    #[test]
    fn a_block_the_bot_ended_its_turn_with_only_proposes() {
        let block = "```loomfox-action\n{\"tasks\": [{\"title\": \"Research\", \"assignee\": \"mira\", \"start\": true}]}\n```";
        assert!(trailing_block(&format!("Sent.\n\n{block}\n")).unwrap().contains("Research"));
        // Not at its end, quoted inside another fence, indented, left open, or after an open fence.
        for said in [
            format!("{block}\nAnd more words."),
            format!("```text\n{block}\n```"),
            format!("Look:\n    {block}"),
            "Sent.\n```loomfox-action\n{\"tasks\": []}".to_string(),
            format!("```\nopen fence\n{block}"),
            "Nothing to do.".to_string(),
            String::new(),
        ] {
            assert_eq!(trailing_block(&said), None, "{said}");
        }
        let json = trailing_block(block).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let company = kitsune(tmp.path());
        // Asked to start, by the lead: still only proposed, not to start.
        let acted = propose(&company.path, "reed", Some(&json), "make a task for Mira and start it").unwrap();
        assert!(acted.made.is_empty() && acted.opens.is_empty());
        assert_eq!(acted.proposed.len(), 1);
        assert!(!acted.proposed[0].start);
        assert!(crate::task::list(&company.projects()[0], &[], &|id| id.to_string()).is_empty(), "nothing made");
        // Not asked, by a bot that is not the lead: nothing.
        assert_eq!(propose(&company.path, "mira", Some(&json), "how is it going"), None);
        // Fire only opens its confirm.
        let fire = propose(&company.path, "reed", Some(r#"{"fire": {"bot": "mira", "successor": null}}"#), "fire Mira").unwrap();
        assert_eq!(fire.opens, vec![Action::Fire { bot: "mira".into(), successor: None }]);
        // A block that doesn't read: no card.
        assert_eq!(propose(&company.path, "reed", Some("{not json"), "make a task"), None);
    }
    #[test]
    fn the_ledger_lives_in_app_state_not_a_bot_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let company = kitsune(tmp.path());
        let dir = ledger_dir(&company.path, "dm-reed").unwrap();
        assert!(!dir.starts_with(&company.path), "{}", dir.display());
        assert_eq!(dir, ledger_dir(&company.path, "dm-reed").unwrap());
        assert_ne!(dir, ledger_dir(&company.path, "ch-general").unwrap());
        assert_ne!(dir, ledger_dir(&tmp.path().join("other"), "dm-reed").unwrap());
        assert!(ledger_dir(&company.path, "../../x").unwrap().ends_with("______x"));
    }

    #[test]
    fn an_answer_acts_once_and_its_ledger_keeps_what_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let company = kitsune(tmp.path());
        let json = r#"{"tasks": [{"title": "Hero", "assignee": "mira", "start": true}], "hire": {"name": "Wren", "role": "backend"}}"#;
        // You asked to make and start it: made, to start; the hire waits for the app to open it.
        let acted = act(&company.path, "reed", Some(json), "make a task for Mira and start it").unwrap();
        assert_eq!(acted.made.len(), 1);
        assert!(acted.made[0].to_start);
        assert!(matches!(acted.opens[..], [Action::Hire { .. }]));
        // You only talked it over: proposed, nothing made.
        let acted = act(&company.path, "reed", Some(json), "what would you do about the hero?").unwrap();
        assert!(acted.made.is_empty() && acted.proposed.len() == 1);
        // A bad block is kept as its reason.
        assert!(act(&company.path, "reed", Some(r#"{"fire": {"bot": "ghost"}}"#), "fire ghost").unwrap().error.unwrap().contains("isn't a bot"));
        assert_eq!(act(&company.path, "reed", None, "hi"), None);
        // The ledger.
        let dir = tmp.path().join("dm");
        let made = vec![Made { title: "Hero".into(), assignee: "mira".into(), project: "website".into(), id: Some("KTS-9".into()), ..Made::default() }];
        record_made(&dir, "t1", &made).unwrap();
        record_start(&dir, "KTS-9", Some(&snapshot("Hero", "")), &Ok(4)).unwrap();
        record_start(&dir, "KTS-8", None, &Err("Mira is paused".into())).unwrap();
        let ledger = Ledger::read(&dir);
        assert_eq!(ledger.made_for("t1", &acted), &made[..]);
        assert_eq!(ledger.starts.get("KTS-9"), Some(&Ok(4)));
        let acted = Acted { made: made.clone(), ..Acted::default() };
        record_acted(&dir, "t2", &acted).unwrap();
        let ledger = Ledger::read(&dir);
        assert_eq!(ledger.acted.get("t2"), Some(&acted));
        assert_eq!(ledger.made_for("t1", &Acted::default()), &made[..], "the proposal's makes stay");
        assert_eq!(ledger.starts.get("KTS-8"), Some(&Err("Mira is paused".to_string())));
        assert_eq!(ledger.approved.get("KTS-9"), Some(&snapshot("Hero", "")));
        assert_ne!(snapshot("Hero", "a"), snapshot("Hero", "b"));
        assert_ne!(snapshot("ab", ""), snapshot("a", "b"));
        // A changed task's live text replaces what the card shows; its start isn't touched.
        assert_eq!(ledger.shown(&made[0]), ("Hero".to_string(), String::new()));
        record_live(&dir, "KTS-9", "Hero v2", "now with a carousel").unwrap();
        let ledger = Ledger::read(&dir);
        assert_eq!(ledger.shown(&made[0]), ("Hero v2".to_string(), "now with a carousel".to_string()));
        assert_eq!(ledger.starts.get("KTS-9"), Some(&Ok(4)));
    }
}
