//! A workflow's runs: `companies/{co}/workflows/{id}/runs/{run}.toml`, one file per run.
//!
//! A run is one task in the workflow's project. Step 1 makes the task and hands it to its
//! worker; each worker step after it is the same task handed on, its hand-off (the step before's
//! report) posted to the worker as mail before its dispatch starts, so [`crate::dispatch::start`]
//! hands the mail into the new run. A step's `loomfox done` ends the step instead of telling you
//! ([`step_done`]): its report is the next step's hand-off. A one-of-several step goes to the
//! worker the hand-off names ([`pick`]); a step for you is an approval in Needs you, Approve or
//! Send back (back to the worker before, with your note). Spend past the run's budget pauses the
//! run with a budget approval.
//!
//! Nothing here starts an agent: [`begin_step`] says who to dispatch, and the caller (the app or
//! `loomfox done`, through loomfox-host) starts it and records it with [`record_dispatch`].
//!
//! A scheduled run's id is its slot (`s2026-12-07-0900`), made with an exclusive create, so one
//! slot runs at most once however many times it is checked ([`claim`]).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::approval::{self, NewApproval};
use crate::mail::{self, Kind, Mailbox, NewMail};
use crate::task::{self, NewTask};
use crate::time::{self, Local};
use crate::workflow::{self, DAYS, When, Who, Workflow};
use crate::{Company, write_atomic};

/// The most of a step's report kept as the next step's hand-off.
pub const HANDOFF_CAP: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Running,
    /// A step for you, in Needs you.
    WaitingYou,
    /// Over budget, or a one-of-several step no one was named for: asking you.
    Paused,
    Done,
    /// You declined, or a budget you wouldn't raise.
    Stopped,
    /// A step couldn't start.
    Failed,
}

impl Status {
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Stopped | Self::Failed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::WaitingYou => "Waiting for you",
            Self::Paused => "Paused",
            Self::Done => "Done",
            Self::Stopped => "Stopped",
            Self::Failed => "Failed",
        }
    }
}

/// Where one of a run's steps stands, as the Workflows pages show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    Working,
    /// A step for you, in Needs you.
    WaitingYou,
    /// Asking you about its budget, or who takes it.
    Paused,
    Failed,
    Stopped,
    /// Not reached yet (or never, in a run that ended before it).
    Queued,
}

/// Each of a run's `steps` steps: done before the one it is on, that one as the run stands,
/// queued after it.
pub fn step_states(run: &Run, steps: usize) -> Vec<StepState> {
    (0..steps)
        .map(|ix| match ix.cmp(&run.step) {
            std::cmp::Ordering::Less => StepState::Done,
            std::cmp::Ordering::Greater => StepState::Queued,
            std::cmp::Ordering::Equal => match run.status {
                Status::Running => StepState::Working,
                Status::WaitingYou => StepState::WaitingYou,
                Status::Paused => StepState::Paused,
                Status::Failed => StepState::Failed,
                Status::Stopped => StepState::Stopped,
                Status::Done => StepState::Done,
            },
        })
        .collect()
}

/// A run's number, "#12": its place among the workflow's `runs` (newest first, as [`list`]
/// gives them), counting the first run as 1.
pub fn number(runs: &[Run], id: &str) -> Option<usize> {
    runs.iter().position(|run| run.id == id).map(|ix| runs.len() - ix)
}

/// When `workflow` next runs by itself after `now`: "today 09:00", "tomorrow 02:00",
/// "Fri 17:00", or a week or more ahead (monthly) "Jan 1 08:00". None when it only runs when
/// you start it, or is switched off.
pub fn next(workflow: &Workflow, now: &Local) -> Option<String> {
    if workflow.paused {
        return None;
    }
    let time = match &workflow.when {
        When::Manual => return None,
        When::Weekly { time, .. } | When::Daily { time } | When::Monthly { time, .. } => time,
    };
    if !workflow::valid_time(time) {
        return None;
    }
    let passed = now.hm.as_str() >= time.as_str();
    let ahead = match &workflow.when {
        When::Weekly { day, .. } => match (DAYS.iter().position(|name| name == day)? + 7 - now.weekday % 7) % 7 {
            0 if passed => 7,
            ahead => ahead,
        },
        When::Monthly { day, .. } => {
            (0..=62).find(|ahead| (*ahead > 0 || !passed) && shift(&now.date, *ahead as i64).is_some_and(|date| monthly_on(&date, *day)))?
        },
        _ => usize::from(passed),
    };
    let when = match ahead {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        // A weekly one is at most a week ahead; a monthly one past that reads by its date.
        7.. if matches!(workflow.when, When::Monthly { .. }) => month_day(&shift(&now.date, ahead as i64)?),
        _ => ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][(now.weekday + ahead) % 7].to_string(),
    };
    Some(format!("{when} {time}"))
}

/// One step as this run took it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepRun {
    /// Its place in the workflow, from 0.
    pub step: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<u32>,
    pub started: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// What it handed on: a worker's report, or your note.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub report: String,
}

/// Why a run is waiting on an approval.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asking {
    /// A step for you.
    #[default]
    Step,
    /// Past its budget.
    Budget,
    /// A one-of-several step whose hand-off named no one (or more than one).
    Pick,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// Its file's name: `s{date}-{HHMM}` for a scheduled slot, else `r{…}`.
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub workflow: String,
    #[serde(skip)]
    pub file: PathBuf,
    pub started: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The local slot it ran for (`2026-12-07 09:00`); None when you started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub status: Status,
    /// The step it is on, from 0.
    pub step: usize,
    /// Dollars it may spend: the workflow's budget, raised by each budget approval.
    pub budget: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Its task's short id or key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The approval it waits on, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<u32>,
    #[serde(default)]
    pub asking: Asking,
    /// Who a paused one-of-several step went to when you approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<String>,
    /// Why it is paused, stopped or failed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, rename = "step_run")]
    pub steps: Vec<StepRun>,
}

impl Run {
    /// The step under way: the last one taken.
    pub fn current(&self) -> Option<&StepRun> {
        self.steps.last()
    }

    /// The latest hand-off: the last report or note.
    pub fn handoff(&self) -> Option<&StepRun> {
        self.steps.iter().rev().find(|step| !step.report.is_empty())
    }
}

pub fn dir(company: &Path, workflow: &str) -> PathBuf {
    workflow::root(company).join(workflow).join("runs")
}

fn read(file: &Path, workflow: &str) -> Option<Run> {
    let text = crate::read_regular(file)?;
    let mut run: Run = toml::from_str(&text).ok()?;
    run.id = file.file_stem()?.to_str()?.to_string();
    run.workflow = workflow.to_string();
    run.file = file.to_path_buf();
    Some(run)
}

/// A workflow's runs, newest first.
pub fn list(company: &Path, workflow: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = crate::list_dir(&dir(company, workflow))
        .into_iter()
        .filter(|entry| !entry.is_dir && entry.name.ends_with(".toml"))
        .filter_map(|entry| read(&entry.path, workflow))
        .collect();
    runs.sort_by(|a, b| b.started.cmp(&a.started).then(b.id.cmp(&a.id)));
    runs
}

pub fn get(company: &Path, workflow: &str, id: &str) -> Option<Run> {
    (!id.is_empty() && crate::fox::slug_or(id, "") == id).then(|| read(&dir(company, workflow).join(format!("{id}.toml")), workflow)).flatten()
}

pub fn save(run: &Run) -> Result<(), String> {
    let text = toml::to_string(run).map_err(|error| error.to_string())?;
    write_atomic(&run.file, text.as_bytes()).map_err(|error| format!("{}: {error}", run.file.display()))
}

/// The id a scheduled slot's run gets: `2026-12-07 09:00` is `s2026-12-07-0900`.
pub fn slot_id(slot: &str) -> String {
    format!("s{}", slot.replace(' ', "-").replace(':', ""))
}

fn new_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("r{nanos:x}")
}

/// Starts a run record for `workflow`: for `slot` (made only if no run has it: None when one
/// has), or by you. Its first step is begun with [`begin_step`].
pub fn claim(company: &Path, workflow: &Workflow, slot: Option<&str>) -> Result<Option<Run>, String> {
    let dir = dir(company, &workflow.id);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let id = slot.map(slot_id).unwrap_or_else(new_id);
    let file = dir.join(format!("{id}.toml"));
    let run = Run {
        id,
        workflow: workflow.id.clone(),
        file: file.clone(),
        started: time::now(),
        slot: slot.map(str::to_string),
        budget: workflow.budget_per_run,
        project: workflow.works_in.project.clone(),
        ..Run::default()
    };
    let text = toml::to_string(&run).map_err(|error| error.to_string())?;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&file) {
        Ok(mut out) => {
            out.write_all(text.as_bytes()).and_then(|_| out.sync_all()).map_err(|error| format!("{}: {error}", file.display()))?;
            Ok(Some(run))
        },
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// A date's year, month and day.
fn ymd(date: &str) -> Option<(i64, i64, i64)> {
    let mut parts = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// `date` (`YYYY-MM-DD`) moved `by` days.
fn shift(date: &str, by: i64) -> Option<String> {
    let (y, m, d) = ymd(date)?;
    // Howard Hinnant's days-from-civil, then back with time::civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468 + by;
    (days >= 0).then(|| time::civil(days as u64 * 86_400).0)
}

/// The day before `date` (`YYYY-MM-DD`).
fn day_before(date: &str) -> Option<String> {
    shift(date, -1)
}

/// Whether a monthly workflow on `day` runs on `date`: that day, or the month's last when the
/// month is shorter (the 31st runs on Feb 28).
fn monthly_on(date: &str, day: u8) -> bool {
    let Some((y, m, d)) = ymd(date) else { return false };
    d == i64::from(day).min(i64::from(workflow::days_in_month(y, m as u32)))
}

/// "Jan 1" for `2027-01-01`.
fn month_day(date: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match ymd(date) {
        Some((_, m, d)) if (1..=12).contains(&m) => format!("{} {d}", MONTHS[m as usize - 1]),
        _ => date.to_string(),
    }
}

/// The workflow's slots at or before `now`, newest first, over the last `days` days: each as
/// (`YYYY-MM-DD HH:MM`, its weekday, whole days back).
fn slots_back(workflow: &Workflow, now: &Local, days: usize) -> Vec<(String, usize, usize)> {
    let time = match &workflow.when {
        When::Manual => return Vec::new(),
        When::Weekly { time, .. } | When::Daily { time } | When::Monthly { time, .. } => time,
    };
    if !workflow::valid_time(time) {
        return Vec::new();
    }
    let runs_on = |date: &str, weekday: usize| match &workflow.when {
        When::Weekly { day, .. } => DAYS.get(weekday).copied() == Some(day.as_str()),
        When::Monthly { day, .. } => monthly_on(date, *day),
        _ => true,
    };
    let mut out = Vec::new();
    let (mut date, mut weekday) = (now.date.clone(), now.weekday);
    for back in 0..=days {
        let on = runs_on(&date, weekday);
        if on && (back > 0 || now.hm.as_str() >= time.as_str()) {
            out.push((format!("{date} {time}"), weekday, back));
        }
        let Some(before) = day_before(&date) else { break };
        date = before;
        weekday = (weekday + 6) % 7;
    }
    out
}

/// Whether the slot `back` days ago at `hm` is under 24 hours before `now`.
fn within_a_day(back: usize, hm: &str, now: &Local) -> bool {
    back == 0 || (back == 1 && hm > now.hm.as_str())
}

/// The slot to run now: the workflow's latest, if it came less than 24 hours ago and not before
/// the workflow was made. Older ones are [`missed`], never run without you.
pub fn due(workflow: &Workflow, now: &Local, created: &Local) -> Option<String> {
    let (slot, _, back) = slots_back(workflow, now, 1).into_iter().next()?;
    let made = format!("{} {}", created.date, created.hm);
    (within_a_day(back, &slot[11..], now) && slot >= made).then_some(slot)
}

/// The latest slot that came over 24 hours ago with no run since (and not before the workflow
/// was made): shown as "Missed Mon 09:00 · Run now", never run by itself. As (slot, its label).
pub fn missed(workflow: &Workflow, runs: &[Run], now: &Local, created: &Local) -> Option<(String, String)> {
    // A month back for a monthly workflow, so a missed 1st still shows mid-month.
    let monthly = matches!(workflow.when, When::Monthly { .. });
    let (slot, weekday, back) = slots_back(workflow, now, if monthly { 31 } else { 8 }).into_iter().next()?;
    if within_a_day(back, &slot[11..], now) || slot < format!("{} {}", created.date, created.hm) {
        return None;
    }
    let since = runs.iter().any(|run| {
        run.slot.as_deref().is_some_and(|taken| taken >= slot.as_str())
            || time::parse_rfc3339(&run.started).map(time::local).is_some_and(|at| format!("{} {}", at.date, at.hm) >= slot)
    });
    if since {
        return None;
    }
    let day = if monthly { month_day(&slot[..10]) } else { ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][weekday % 7].to_string() };
    let label = format!("{day} {}", &slot[11..]);
    Some((slot, label))
}

/// Which of `options` (ids, with `names` for each) the hand-off `text` names: a `Next:` line
/// first, else the one option mentioned anywhere. None when it names no one or several.
pub fn pick(options: &[String], names: &[String], text: &str) -> Option<String> {
    let mentions = |part: &str| -> Vec<String> {
        let words: Vec<String> = part
            .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        options
            .iter()
            .enumerate()
            .filter(|(ix, id)| {
                let name = names.get(*ix).map(|name| name.to_lowercase()).unwrap_or_default();
                words.iter().any(|word| *word == id.to_lowercase() || (!name.is_empty() && *word == name))
            })
            .map(|(_, id)| id.clone())
            .collect()
    };
    let next = text.lines().rev().find_map(|line| {
        let line = line.trim().trim_start_matches(['*', '-', '#', ' ']);
        let lower = line.to_lowercase();
        ["next:", "hand off to:", "handoff:", "hand-off:"].iter().find_map(|tag| lower.starts_with(tag).then(|| line[tag.len()..].to_string()))
    });
    for part in next.iter().map(String::as_str).chain([text]) {
        let found = mentions(part);
        if found.len() == 1 {
            return found.into_iter().next();
        }
        if found.len() > 1 {
            return None;
        }
    }
    None
}

/// Dollars the run's sessions have spent so far.
pub fn spent(company: &Company, run: &Run) -> f64 {
    let sessions: Vec<String> = run
        .steps
        .iter()
        .filter_map(|step| step.dispatch)
        .filter_map(|n| crate::dispatch::get(company, n))
        .map(|dispatch| dispatch.session_id)
        .collect();
    if sessions.is_empty() {
        return 0.0;
    }
    let mut months = vec![crate::usage::this_month()];
    if let Some(start) = time::parse_rfc3339(&run.started).map(time::month_of)
        && !months.contains(&start)
    {
        months.push(start);
    }
    months
        .iter()
        .map(|month| {
            let by = crate::usage::spend_by_session(&company.path, month);
            sessions.iter().filter_map(|session| by.get(session)).sum::<f64>()
        })
        .sum()
}

/// What happens next in a run.
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// Start `worker` on the run's task in `project` with `prompt`; record it with
    /// [`record_dispatch`].
    Dispatch { worker: String, project: String, task: String, prompt: String },
    /// An approval is waiting in Needs you.
    Asked(u32),
    /// The run is over.
    Finished,
}

fn worker_name(company: &Company, id: &str) -> String {
    crate::fox::shown_name(&company.path, id)
}

fn cap(text: &str) -> String {
    let text = text.trim();
    if text.len() <= HANDOFF_CAP {
        return text.to_string();
    }
    let mut end = HANDOFF_CAP;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n…cut", &text[..end])
}

/// What a worker is told for step `ix`: the step, the hand-off, and how to finish it.
pub fn step_prompt(company: &Company, workflow: &Workflow, ix: usize, handoff: Option<&str>) -> String {
    let step = &workflow.steps[ix];
    let after = match workflow.steps.get(ix + 1).map(|next| &next.who) {
        None => "This is the last step.".to_string(),
        Some(Who::You) => "The user approves what you hand on before anything goes further.".to_string(),
        Some(Who::Worker { id }) => format!("{} takes it on from your report.", worker_name(company, id)),
        Some(Who::ByWhere { options, rule }) => {
            let names: Vec<String> = options.iter().map(|id| format!("{} ({id})", worker_name(company, id))).collect();
            format!(
                "The next step goes to one of {}, picked {}. End your report with a line `Next: <id>` naming exactly one of them.",
                names.join(" or "),
                rule.trim().to_lowercase()
            )
        },
    };
    let handoff = handoff.map(|text| format!("\nThe step before handed this on:\n<handoff>\n{text}\n</handoff>\n")).unwrap_or_default();
    format!(
        "You are doing step {n} of {total} of the workflow \"{name}\" for {company}: {title}.\n\n{rule}\n{handoff}\n\
         When this step is done, write what you did and what you found to a file and run `loomfox done --report <file>`. {after}",
        n = ix + 1,
        total = workflow.steps.len(),
        name = workflow.name,
        company = company.name,
        title = step.title,
        rule = step.rule.trim(),
    )
}

fn ask(company: &Company, workflow: &Workflow, run: &mut Run, asking: Asking, new: NewApproval) -> Result<Next, String> {
    let approval = approval::create(&company.path, &NewApproval { workflow: Some(format!("{}/{}", workflow.id, run.id)), ..new })?;
    run.status = if asking == Asking::Step { Status::WaitingYou } else { Status::Paused };
    run.asking = asking;
    run.approval = Some(approval.n);
    save(run)?;
    Ok(Next::Asked(approval.n))
}

/// Begins the step the run is on: says who to dispatch, files your approval, or ends the run.
/// Past its budget, the run pauses and asks you to raise it first.
pub fn begin_step(company: &Company, workflow: &Workflow, run: &mut Run) -> Result<Next, String> {
    run.approval = None;
    run.reason.clear();
    let Some(step) = workflow.steps.get(run.step) else {
        run.status = Status::Done;
        run.ended = Some(time::now());
        save(run)?;
        return Ok(Next::Finished);
    };
    let spent = spent(company, run);
    if spent > run.budget {
        run.reason = format!("It has spent ${spent:.2} of its ${:.2}.", run.budget);
        return ask(company, workflow, run, Asking::Budget, NewApproval {
            kind: approval::Kind::Budget,
            title: format!("{}: over its budget", workflow.name),
            summary: format!("This run has spent ${spent:.2}; its budget is ${:.2}. Step {} of {} is next.", run.budget, run.step + 1, workflow.steps.len()),
            on_approval: format!("The run may spend ${:.2} more and goes on.", workflow.budget_per_run),
            requested_by: crate::fox::GOD.into(),
            project: run.project.clone(),
            task: run.task.clone(),
            ..NewApproval::default()
        });
    }
    let handoff = run.handoff().map(|step| step.report.clone());
    let worker = match &step.who {
        Who::You => {
            let next = match workflow.steps.get(run.step + 1) {
                Some(next) => format!("The run goes on to step {}: {}.", run.step + 2, next.title),
                None => "The run ends.".into(),
            };
            let requested_by = run.steps.iter().rev().find_map(|step| step.worker.clone()).unwrap_or_else(|| crate::fox::GOD.into());
            run.steps.push(StepRun { step: run.step, started: time::now(), ..StepRun::default() });
            let asked = ask(company, workflow, run, Asking::Step, NewApproval {
                kind: approval::Kind::Decision,
                title: format!("{}: {}", workflow.name, step.title),
                summary: step.rule.trim().to_string(),
                on_approval: next,
                requested_by,
                project: run.project.clone(),
                task: run.task.clone(),
                body: handoff.unwrap_or_default(),
                ..NewApproval::default()
            })?;
            if let (Next::Asked(n), Some(last)) = (&asked, run.steps.last_mut()) {
                last.approval = Some(*n);
                save(run)?;
            }
            return Ok(asked);
        },
        Who::Worker { id } => id.clone(),
        Who::ByWhere { options, .. } => {
            let names: Vec<String> = options.iter().map(|id| worker_name(company, id)).collect();
            let named = run.picked.take().or_else(|| handoff.as_deref().and_then(|text| pick(options, &names, text)));
            match named.filter(|id| options.contains(id)) {
                Some(id) => id,
                None => {
                    run.reason = format!("Step {}'s hand-off named neither {}.", run.step + 1, names.join(" nor "));
                    return ask(company, workflow, run, Asking::Pick, NewApproval {
                        kind: approval::Kind::Decision,
                        title: format!("{}: who takes step {}?", workflow.name, run.step + 1),
                        summary: format!("{} The step goes to one of {}.", run.reason, names.join(" or ")),
                        on_approval: format!("{} takes it, or whoever of them you name in your note.", names[0]),
                        requested_by: crate::fox::GOD.into(),
                        project: run.project.clone(),
                        task: run.task.clone(),
                        body: handoff.unwrap_or_default(),
                        ..NewApproval::default()
                    });
                },
            }
        },
    };
    let project_id = workflow.works_in.project.clone().ok_or("Pick a project in Works in, so its bots have somewhere to work.")?;
    let project = company
        .projects()
        .into_iter()
        .find(|project| project.id == project_id && !project.removed)
        .ok_or_else(|| format!("There is no project {project_id}."))?;
    let key = match &run.task {
        Some(key) => {
            let found = crate::orchestrate::find_task(&project, &[], key)?;
            task::assign(&project, &found, Some(&worker))?;
            key.clone()
        },
        None => {
            let date = time::local(time::now_secs()).date;
            let body = workflow
                .steps
                .iter()
                .enumerate()
                .map(|(ix, step)| format!("{}. {}: {}", ix + 1, step.title, step.rule.trim()))
                .collect::<Vec<_>>()
                .join("\n");
            // Made by a start of this step that was cut short before the run said so: that one.
            let mark = format!("Run {}/{}.", workflow.id, run.id);
            let found = task::list(&project, &[], &|id: &str| id.to_string()).into_iter().find(|task| task.body.lines().any(|line| line.trim() == mark));
            let made = match found {
                Some(found) => found,
                None => task::create(&project, &NewTask {
                    title: format!("{} · {date}", workflow.name),
                    body: format!("A run of the workflow \"{}\".\n\n{body}\n\n{mark}", workflow.name),
                    fox: Some(worker.clone()),
                    ..NewTask::default()
                })?,
            };
            crate::approval::outcome::stop_here("run-task");
            let key = made.id.clone().unwrap_or(made.key.clone());
            run.task = Some(key.clone());
            key
        },
    };
    // The hand-off goes as mail, waiting for the worker's run: dispatch::start hands it in.
    if let (Some(text), Some(from)) = (&handoff, run.handoff()) {
        let (handle, name) = match (&from.worker, from.dispatch) {
            (Some(worker), Some(n)) => (format!("dispatch:{n}"), worker_name(company, worker)),
            _ => (crate::fox::GOD.to_string(), "You".to_string()),
        };
        // Once for each time a step is taken: the steps taken so far count them.
        let what = format!("hand-off {}/{} {}", workflow.id, run.id, run.steps.len());
        mail::post_once(&company.path, &Mailbox::Worker(worker.clone()), NewMail {
            from: handle,
            from_name: name,
            to: format!("worker:{worker}"),
            kind: Kind::Message,
            subject: format!("Hand-off: {} · step {} of {}", workflow.name, run.step + 1, workflow.steps.len()),
            body: text.clone(),
            reply_to: None,
            task: Some(key.clone()),
            interrupt: false,
            about: None,
        }, &what)?;
    }
    let prompt = step_prompt(company, workflow, run.step, handoff.as_deref());
    run.steps.push(StepRun { step: run.step, worker: Some(worker.clone()), started: time::now(), ..StepRun::default() });
    run.status = Status::Running;
    save(run)?;
    Ok(Next::Dispatch { worker, project: project_id, task: key, prompt })
}

/// The step's dispatch has started.
pub fn record_dispatch(run: &mut Run, n: u32) -> Result<(), String> {
    if let Some(last) = run.steps.last_mut() {
        last.dispatch = Some(n);
    }
    save(run)
}

/// A step couldn't start: the run fails, saying why.
pub fn fail(run: &mut Run, why: &str) -> Result<(), String> {
    run.status = Status::Failed;
    run.reason = format!("Step {}: {}", run.step + 1, why.trim_end_matches('.'));
    run.ended = Some(time::now());
    save(run)
}

/// You stop a run that isn't finished: it reads as stopped at the step it was on, that step
/// ends, and an approval it waited on is declined (so it leaves Needs you). Returns the
/// dispatches the step had running, for the caller to end their sessions (loomfox-host's
/// `summon::stop`). Nothing here ends a session.
pub fn stop(company: &Path, run: &mut Run) -> Result<Vec<u32>, String> {
    if run.status.finished() {
        return Err(format!("This run is already {}.", run.status.label().to_lowercase()));
    }
    let live: Vec<u32> = run.steps.iter().filter(|step| step.ended.is_none()).filter_map(|step| step.dispatch).collect();
    let now = time::now();
    for step in run.steps.iter_mut().filter(|step| step.ended.is_none()) {
        step.ended = Some(now.clone());
    }
    if let Some(n) = run.approval.take()
        && let Ok(waiting) = approval::get(company, &n.to_string())
        && !waiting.status.decided()
    {
        approval::decide(company, &waiting, approval::Status::Declined, Some("You stopped the run."), None)?;
    }
    run.status = Status::Stopped;
    run.reason = format!("You stopped it at step {}.", run.step + 1);
    run.ended = Some(now);
    save(run)?;
    Ok(live)
}

/// Every run of every workflow in `company` that isn't finished, with its workflow.
pub fn open(company: &Company) -> Vec<(Workflow, Run)> {
    workflow::list(&company.path)
        .into_iter()
        .flat_map(|workflow| {
            list(&company.path, &workflow.id).into_iter().filter(|run| !run.status.finished()).map(move |run| (workflow.clone(), run))
        })
        .collect()
}

/// `loomfox done` from dispatch `n`: when it was a workflow step, the step ends with `report`
/// as its hand-off and the run begins its next step. None when no run is waiting on `n`.
pub fn step_done(company: &Company, n: u32, report: &str) -> Option<Result<(Workflow, Run, Next), String>> {
    let (workflow, mut run) = open(company).into_iter().find(|(_, run)| {
        run.status == Status::Running && run.current().is_some_and(|step| step.dispatch == Some(n) && step.ended.is_none())
    })?;
    let step = run.steps.last_mut()?;
    step.ended = Some(time::now());
    step.report = cap(report);
    if step.report.is_empty() {
        step.report = "(no report)".into();
    }
    run.step += 1;
    Some(begin_step(company, &workflow, &mut run).map(|next| (workflow, run, next)))
}

/// The step a workflow run began when dispatch `after` finished its step ([`step_done`]) and
/// hasn't started yet: its run and what to start, as [`begin_step`] said. None when no run
/// waits on a start after `after`.
pub fn pending_after(company: &Company, after: u32) -> Option<(Workflow, Run, Next)> {
    open(company).into_iter().find_map(|(workflow, run)| {
        if run.status != Status::Running || run.steps.len() < 2 {
            return None;
        }
        let last = run.steps.last()?;
        let before = &run.steps[run.steps.len() - 2];
        if before.dispatch != Some(after) || last.dispatch.is_some() || last.ended.is_some() || last.step != run.step {
            return None;
        }
        let worker = last.worker.clone()?;
        let project = workflow.works_in.project.clone()?;
        let task = run.task.clone()?;
        let prompt = step_prompt(company, &workflow, run.step, run.handoff().map(|step| step.report.as_str()));
        Some((workflow, run, Next::Dispatch { worker, project, task, prompt }))
    })
}

/// A lock file made with `create_new`, removed when dropped. One left over a minute (by a
/// process that died) is taken over.
struct Lock(PathBuf);

impl Lock {
    fn take(path: &Path) -> Option<Lock> {
        let _ = std::fs::create_dir_all(path.parent()?);
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(_) => return Some(Lock(path.to_path_buf())),
                Err(_) => {
                    let stale = std::fs::metadata(path).and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age.as_secs() > 60);
                    if !stale {
                        return None;
                    }
                    let _ = std::fs::remove_file(path);
                },
            }
        }
        None
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Moves on every run whose approval you have decided: a step for you approved goes on, sent
/// back goes to the worker before with your note, declined stops the run; a budget raised goes
/// on; a pick approved goes to whoever your note names, else the first choice.
pub fn on_decisions(company: &Company) -> Vec<Result<(Workflow, Run, Next), String>> {
    let mut out = Vec::new();
    // One at a time (the app's minute check and a decision can both get here): whoever holds
    // the lock moves the run on; the other finds it moved.
    if !open(company).iter().any(|(_, run)| run.approval.is_some()) {
        return out;
    }
    let Some(_lock) = Lock::take(&workflow::root(&company.path).join(".decisions.lock")) else { return out };
    for (workflow, mut run) in open(company) {
        let Some(n) = run.approval else { continue };
        let Ok(decided) = approval::get(&company.path, &n.to_string()) else { continue };
        // A decision Loomfox has no record of yours for moves nothing.
        if !decided.status.decided() || !decided.verified {
            continue;
        }
        let note = decided.decision_note.clone().unwrap_or_default();
        if decided.status == approval::Status::Declined {
            run.status = Status::Stopped;
            run.reason = format!("You declined \"{}\".", decided.title);
            run.ended = Some(time::now());
            run.approval = None;
            if let Some(last) = run.steps.last_mut().filter(|step| step.approval == Some(n)) {
                last.ended = Some(time::now());
            }
            out.push(save(&run).map(|_| (workflow, run, Next::Finished)));
            continue;
        }
        match (run.asking, decided.status) {
            (Asking::Step, approval::Status::Approved) => {
                if let Some(last) = run.steps.last_mut() {
                    last.ended = Some(time::now());
                }
                run.step += 1;
            },
            (Asking::Step, _) => {
                // Sent back: to the last worker step before this one, with your note.
                if let Some(last) = run.steps.last_mut() {
                    last.ended = Some(time::now());
                    last.report = if note.trim().is_empty() { "Sent back without a note.".into() } else { cap(&note) };
                }
                let back = workflow.steps[..run.step].iter().rposition(|step| step.who != Who::You);
                match back {
                    Some(ix) => {
                        // Back to whoever did that step last, even when it is one of several.
                        run.picked = run.steps.iter().rev().find(|taken| taken.step == ix).and_then(|taken| taken.worker.clone());
                        run.step = ix;
                    },
                    None => {
                        run.status = Status::Stopped;
                        run.reason = "Sent back, with no bot step before it.".into();
                        run.ended = Some(time::now());
                        out.push(save(&run).map(|_| (workflow, run, Next::Finished)));
                        continue;
                    },
                }
            },
            (Asking::Budget, approval::Status::Approved) => run.budget += workflow.budget_per_run,
            (Asking::Pick, approval::Status::Approved) => {
                if let Some(Who::ByWhere { options, .. }) = workflow.steps.get(run.step).map(|step| &step.who) {
                    let names: Vec<String> = options.iter().map(|id| worker_name(company, id)).collect();
                    run.picked = pick(options, &names, &note).or_else(|| options.first().cloned());
                }
            },
            // Changes asked on a budget or a pick: stay paused until you say yes or no.
            _ => continue,
        }
        out.push(begin_step(company, &workflow, &mut run).map(|next| (workflow, run, next)));
    }
    out
}

/// Starts every workflow due at local time `now` whose slot hasn't run, beginning its first
/// step. Each slot is claimed once, however often this is called.
pub fn start_due(company: &Company, now: &Local) -> Vec<Result<(Workflow, Run, Next), String>> {
    let mut out = Vec::new();
    for workflow in workflow::list(&company.path).into_iter().filter(|workflow| !workflow.paused) {
        let created = time::parse_rfc3339(&workflow.created).map(time::local).unwrap_or_else(|| now.clone());
        let Some(slot) = due(&workflow, now, &created) else {
            if let Some((slot, _)) = missed(&workflow, &list(&company.path, &workflow.id), now, &created) {
                note_missed(company, &workflow, &slot);
            }
            continue;
        };
        match claim(&company.path, &workflow, Some(&slot)) {
            Ok(Some(mut run)) => out.push(begin_step(company, &workflow, &mut run).map(|next| (workflow, run, next))),
            Ok(None) => {},
            Err(error) => out.push(Err(error)),
        }
    }
    out
}

/// Puts a missed slot in the company's activity, once.
fn note_missed(company: &Company, workflow: &Workflow, slot: &str) {
    let seen = crate::activity::recent(&company.path, 2000).into_iter().any(|event| {
        event.verb == crate::activity::verb::WORKFLOW_MISSED && event.task.as_deref() == Some(workflow.id.as_str()) && event.detail.as_deref() == Some(slot)
    });
    if !seen {
        let mut event = crate::activity::Event::new(crate::activity::verb::WORKFLOW_MISSED).detail(slot);
        event.by = crate::fox::GOD.to_string();
        event.task = Some(workflow.id.clone());
        event.title = Some(workflow.name.clone());
        crate::activity::append(&company.path, &event);
    }
}

/// Runs whose worker stopped without `loomfox done`, or whose task you stopped: failed or
/// stopped, at the step they were on. Returns the runs it changed.
pub fn reconcile(company: &Company) -> Vec<Run> {
    let projects = company.projects();
    let mut changed = Vec::new();
    for workflow in workflow::list(&company.path) {
        for mut run in list(&company.path, &workflow.id).into_iter().filter(|run| !run.status.finished()) {
            let task = match (&run.project, &run.task) {
                (Some(project), Some(key)) => projects.iter().find(|candidate| candidate.id == *project).and_then(|home| crate::orchestrate::find_task(home, &[], key).ok()),
                _ => None,
            };
            let at = run.step + 1;
            let why = if task.as_ref().is_some_and(|task| task.status == task::TaskStatus::Discarded) {
                Some((Status::Stopped, format!("You stopped its task at step {at}.")))
            } else if run.status == Status::Running
                && let Some(n) = run.current().and_then(|step| if step.ended.is_none() { step.dispatch } else { None })
                && let Some(dispatch) = crate::dispatch::get(company, n)
                && let Some(ended) = dispatch.ended.as_deref().and_then(time::parse_rfc3339)
                // `loomfox done` ends the dispatch as it moves the run on: a minute's grace for
                // that. Any other end (its program exited, you closed it, the host went) is final.
                && (dispatch.ended_how.as_deref().is_some_and(|how| how != crate::run_end::How::Done.word()) || ended + 60 < time::now_secs())
            {
                let who = run.current().and_then(|step| step.worker.clone()).unwrap_or_default();
                Some(match dispatch.ended_how.as_deref() {
                    Some("closed") => (Status::Stopped, format!("You closed {who}'s session at step {at}.")),
                    Some("host_lost") => (Status::Failed, format!("{who}'s session was lost at step {at} (Loomfox or the computer restarted).")),
                    Some("folder_gone") => (Status::Failed, format!("{who}'s folder went away at step {at}.")),
                    Some("spawn_failed") => (Status::Failed, format!("{who}'s agent couldn't start at step {at}.")),
                    _ => (Status::Failed, format!("{who} stopped at step {at} without reporting.")),
                })
            } else {
                None
            };
            if let Some((status, reason)) = why {
                run.status = status;
                run.reason = reason;
                run.ended = Some(time::now());
                if save(&run).is_ok() {
                    changed.push(run);
                }
            }
        }
    }
    changed
}

/// Run now: a run you start, its first step begun.
pub fn start_now(company: &Company, workflow: &Workflow) -> Result<(Run, Next), String> {
    if workflow.works_in.project.is_none() {
        return Err("Pick a project in Works in, so its bots have somewhere to work.".into());
    }
    let mut run = claim(&company.path, workflow, None)?.ok_or("Couldn't start a run.")?;
    let next = begin_step(company, workflow, &mut run)?;
    Ok((run, next))
}

/// Finished runs (done, stopped or failed) whose tasks are done or cancelled: what Storage's
/// "Clear finished workflow runs" removes. Each with its task's folder, when it still has one.
pub fn finished(company: &Company) -> Vec<(Run, Option<PathBuf>)> {
    let projects = company.projects();
    workflow::list(&company.path)
        .into_iter()
        .flat_map(|workflow| list(&company.path, &workflow.id))
        .filter(|run| run.status.finished())
        .filter_map(|run| {
            let found = match (&run.project, &run.task) {
                (Some(project), Some(key)) => {
                    let home = projects.iter().find(|candidate| candidate.id == *project)?;
                    Some(crate::orchestrate::find_task(home, &[], key).ok()?)
                },
                _ => None,
            };
            match found {
                None => Some((run, None)),
                Some(found) if matches!(found.status, task::TaskStatus::Done | task::TaskStatus::Discarded) => {
                    let folder = found.dir.is_dir().then(|| found.dir.clone());
                    Some((run, folder))
                },
                Some(_) => None,
            }
        })
        .collect()
}

/// Removes a finished run's record.
pub fn remove(run: &Run) -> Result<(), String> {
    if !run.status.finished() {
        return Err("Only a finished run can be cleared.".into());
    }
    std::fs::remove_file(&run.file).map_err(|error| format!("{}: {error}", run.file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fox::{GOD, NewFox, create_fox};
    use crate::workflow::{Step, WorksIn};

    fn at(date: &str, weekday: usize, hm: &str) -> Local {
        Local { date: date.into(), weekday, hm: hm.into() }
    }

    fn company() -> (tempfile::TempDir, Company) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("co");
        std::fs::create_dir_all(path.join("projects/shop")).unwrap();
        std::fs::write(path.join("company.toml"), "name = \"Co\"\n").unwrap();
        std::fs::write(path.join("projects/shop/project.toml"), "name = \"Shop\"\nkind = \"folder\"\n").unwrap();
        for (id, name, to) in [("reed", "Reed", GOD), ("ren", "Ren", "reed"), ("sora", "Sora", "reed")] {
            create_fox(&path, &NewFox { id: id.into(), name: name.into(), reports_to: to.into(), ..NewFox::default() }).unwrap();
        }
        let company = Company::open(&path).unwrap();
        (dir, company)
    }

    fn weekly() -> Workflow {
        Workflow {
            id: "top".into(),
            name: "Top complaint".into(),
            budget_per_run: 10.0,
            created: "2026-11-30T08:00:00Z".into(),
            when: When::Weekly { day: "monday".into(), time: "09:00".into() },
            works_in: WorksIn { project: Some("shop".into()), channel: None },
            steps: vec![
                Step { title: "Read".into(), rule: "Last week's orders.".into(), who: Who::Worker { id: "reed".into() } },
                Step {
                    title: "Fix".into(),
                    rule: "If small.".into(),
                    who: Who::ByWhere { options: vec!["ren".into(), "sora".into()], rule: "By where the fix is".into() },
                },
                Step { title: "Approve".into(), rule: "Before live.".into(), who: Who::You },
            ],
            ..Workflow::default()
        }
    }

    #[test]
    fn a_slot_is_due_once_its_time_has_come_that_day_and_never_before_the_workflow_was_made() {
        let workflow = weekly();
        let made = at("2026-11-30", 0, "08:00");
        assert_eq!(due(&workflow, &at("2026-12-07", 0, "08:59"), &made), None);
        assert_eq!(due(&workflow, &at("2026-12-07", 0, "09:00"), &made).as_deref(), Some("2026-12-07 09:00"));
        assert_eq!(due(&workflow, &at("2026-12-07", 0, "17:30"), &made).as_deref(), Some("2026-12-07 09:00"));
        // Under 24 hours late it still runs, once the app is open; from 24 hours on it doesn't.
        assert_eq!(due(&workflow, &at("2026-12-08", 1, "08:59"), &made).as_deref(), Some("2026-12-07 09:00"));
        assert_eq!(due(&workflow, &at("2026-12-08", 1, "09:00"), &made), None);
        assert_eq!(due(&workflow, &at("2026-12-08", 1, "10:00"), &made), None);
        // A Monday 23:00 slot still runs at 01:00 on Tuesday.
        let late = Workflow { when: When::Weekly { day: "monday".into(), time: "23:00".into() }, ..weekly() };
        assert_eq!(due(&late, &at("2026-12-08", 1, "01:00"), &made).as_deref(), Some("2026-12-07 23:00"));
        // Across a month and a year.
        let sunday = Workflow { when: When::Weekly { day: "thursday".into(), time: "22:00".into() }, ..weekly() };
        assert_eq!(due(&sunday, &at("2027-01-01", 4, "06:00"), &made).as_deref(), Some("2026-12-31 22:00"));
        assert_eq!(day_before("2024-03-01").as_deref(), Some("2024-02-29"));
        // Made Monday at 09:30: that Monday's 09:00 slot is before it.
        assert_eq!(due(&workflow, &at("2026-12-07", 0, "09:31"), &at("2026-12-07", 0, "09:30")), None);
        let daily = Workflow { when: When::Daily { time: "07:30".into() }, ..weekly() };
        assert_eq!(due(&daily, &at("2026-12-09", 2, "07:30"), &made).as_deref(), Some("2026-12-09 07:30"));
        assert_eq!(due(&Workflow { when: When::Manual, ..weekly() }, &at("2026-12-07", 0, "09:00"), &made), None);
        assert_eq!(slot_id("2026-12-07 09:00"), "s2026-12-07-0900");
    }

    #[test]
    fn a_slot_over_a_day_old_is_missed_not_run_until_a_run_comes_after_it() {
        let workflow = weekly();
        let made = at("2026-11-30", 0, "08:00");
        // Under 24 hours: it runs, so it isn't missed.
        assert_eq!(missed(&workflow, &[], &at("2026-12-08", 1, "08:59"), &made), None);
        let missed_at = |now: Local, runs: &[Run]| missed(&workflow, runs, &now, &made);
        assert_eq!(missed_at(at("2026-12-08", 1, "09:00"), &[]), Some(("2026-12-07 09:00".to_string(), "Mon 09:00".to_string())));
        assert_eq!(missed_at(at("2026-12-13", 6, "12:00"), &[]).map(|(_, label)| label).as_deref(), Some("Mon 09:00"));
        // A run of that slot, or any run after it (Run now), clears it.
        let slotted = Run { slot: Some("2026-12-07 09:00".into()), started: "2026-12-07T09:00:00Z".into(), ..Run::default() };
        assert_eq!(missed_at(at("2026-12-09", 2, "12:00"), &[slotted]), None);
        let later = Run { started: crate::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_893_456_000)), ..Run::default() };
        assert_eq!(missed_at(at("2026-12-09", 2, "12:00"), &[later]), None);
        // Before the workflow was made: never missed.
        assert_eq!(missed(&workflow, &[], &at("2026-12-09", 2, "12:00"), &at("2026-12-07", 0, "09:30")), None);
        assert_eq!(missed(&Workflow { when: When::Manual, ..weekly() }, &[], &at("2026-12-09", 2, "12:00"), &made), None);
    }

    #[test]
    fn a_missed_slot_goes_in_the_activity_once() {
        let (_dir, company) = company();
        let workflow = crate::workflow::create(&company, &weekly()).unwrap();
        // Made now, so back-date it to before the slot.
        let file = company.path.join("workflows").join(&workflow.id).join("workflow.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text.replace(&format!("created = \"{}\"", workflow.created), "created = \"2026-11-30T08:00:00Z\"");
        std::fs::write(&file, text).unwrap();
        let now = at("2026-12-09", 2, "12:00");
        assert!(start_due(&company, &now).is_empty());
        assert!(start_due(&company, &now).is_empty());
        let noted: Vec<_> = crate::activity::recent(&company.path, 50).into_iter().filter(|event| event.verb == crate::activity::verb::WORKFLOW_MISSED).collect();
        assert_eq!(noted.len(), 1, "{noted:?}");
        assert_eq!((noted[0].detail.as_deref(), noted[0].title.as_deref()), (Some("2026-12-07 09:00"), Some("Top complaint")));
        assert!(list(&company.path, &workflow.id).is_empty(), "never run by itself");
    }

    #[test]
    fn a_slot_is_claimed_once_however_often_it_is_checked() {
        let (_dir, company) = company();
        let workflow = weekly();
        assert!(claim(&company.path, &workflow, Some("2026-12-07 09:00")).unwrap().is_some());
        assert!(claim(&company.path, &workflow, Some("2026-12-07 09:00")).unwrap().is_none());
        assert_eq!(list(&company.path, "top").len(), 1);
        let now = at("2026-12-07", 0, "09:01");
        // start_due finds that slot taken: nothing new.
        assert!(start_due(&company, &now).is_empty() || list(&company.path, "top").len() == 1);
    }

    #[test]
    fn a_workflow_switched_off_starts_no_run_and_has_no_next_run() {
        let (_dir, company) = company();
        let workflow = Workflow { paused: true, ..weekly() };
        let dir = workflow.dir(&company.path);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("workflow.toml"), workflow::to_toml(&workflow).unwrap()).unwrap();
        assert!(start_due(&company, &at("2026-12-07", 0, "09:01")).is_empty());
        assert!(list(&company.path, "top").is_empty());
        assert_eq!(next(&workflow, &at("2026-12-07", 0, "08:00")), None);
    }

    #[test]
    fn next_says_when_the_schedule_runs_again() {
        let monday = weekly();
        assert_eq!(next(&monday, &at("2026-12-07", 0, "08:59")).as_deref(), Some("today 09:00"));
        assert_eq!(next(&monday, &at("2026-12-07", 0, "09:00")).as_deref(), Some("Mon 09:00"));
        assert_eq!(next(&monday, &at("2026-12-06", 6, "12:00")).as_deref(), Some("tomorrow 09:00"));
        assert_eq!(next(&monday, &at("2026-12-09", 2, "12:00")).as_deref(), Some("Mon 09:00"));
        let friday = Workflow { when: When::Weekly { day: "friday".into(), time: "17:00".into() }, ..weekly() };
        assert_eq!(next(&friday, &at("2026-12-07", 0, "10:00")).as_deref(), Some("Fri 17:00"));
        let daily = Workflow { when: When::Daily { time: "02:00".into() }, ..weekly() };
        assert_eq!(next(&daily, &at("2026-12-07", 0, "01:00")).as_deref(), Some("today 02:00"));
        assert_eq!(next(&daily, &at("2026-12-07", 0, "10:00")).as_deref(), Some("tomorrow 02:00"));
        assert_eq!(next(&Workflow { when: When::Manual, ..weekly() }, &at("2026-12-07", 0, "10:00")), None);
    }

    #[test]
    fn a_monthly_workflow_runs_on_its_day_or_the_last_of_a_short_month() {
        let monthly = |day: u8| Workflow { when: When::Monthly { day, time: "08:00".into() }, ..weekly() };
        let made = at("2026-11-30", 0, "08:00");
        let first = monthly(1);
        // Dec 31 to Jan 1, across the year.
        assert_eq!(next(&first, &at("2026-12-31", 3, "12:00")).as_deref(), Some("tomorrow 08:00"));
        assert_eq!(next(&first, &at("2027-01-01", 4, "07:00")).as_deref(), Some("today 08:00"));
        assert_eq!(next(&first, &at("2027-01-01", 4, "08:00")).as_deref(), Some("Feb 1 08:00"));
        assert_eq!(next(&first, &at("2026-12-27", 6, "12:00")).as_deref(), Some("Fri 08:00"));
        assert_eq!(due(&first, &at("2027-01-01", 4, "08:00"), &made).as_deref(), Some("2027-01-01 08:00"));
        assert_eq!(due(&first, &at("2027-01-02", 5, "07:59"), &made).as_deref(), Some("2027-01-01 08:00"));
        assert_eq!(due(&first, &at("2027-01-02", 5, "08:00"), &made), None);
        assert_eq!(due(&first, &at("2026-12-15", 1, "08:00"), &made), None);
        // The 31st: Feb 28 (29 in a leap year), Apr 30.
        let last = monthly(31);
        assert_eq!(next(&last, &at("2027-02-27", 5, "12:00")).as_deref(), Some("tomorrow 08:00"));
        assert_eq!(due(&last, &at("2027-02-28", 6, "08:00"), &made).as_deref(), Some("2027-02-28 08:00"));
        assert_eq!(due(&last, &at("2028-02-28", 0, "08:00"), &made), None);
        assert_eq!(due(&last, &at("2028-02-29", 1, "08:00"), &made).as_deref(), Some("2028-02-29 08:00"));
        assert_eq!(due(&last, &at("2027-04-30", 4, "09:00"), &made).as_deref(), Some("2027-04-30 08:00"));
        assert_eq!(next(&last, &at("2027-03-31", 2, "09:00")).as_deref(), Some("Apr 30 08:00"));
        // Missed two weeks ago, with no run since: shown by its date.
        assert_eq!(missed(&first, &[], &at("2027-01-15", 4, "12:00"), &made), Some(("2027-01-01 08:00".to_string(), "Jan 1 08:00".to_string())));
        assert_eq!(next(&Workflow { paused: true, ..first }, &at("2026-12-31", 3, "12:00")), None);
    }

    #[test]
    fn step_states_follow_the_step_the_run_is_on_and_runs_count_from_the_first() {
        let run = |step, status| Run { step, status, ..Run::default() };
        use StepState::*;
        assert_eq!(step_states(&run(1, Status::Running), 3), vec![Done, Working, Queued]);
        assert_eq!(step_states(&run(2, Status::WaitingYou), 3), vec![Done, Done, WaitingYou]);
        assert_eq!(step_states(&run(0, Status::Failed), 2), vec![Failed, Queued]);
        assert_eq!(step_states(&run(1, Status::Paused), 2), vec![Done, Paused]);
        assert_eq!(step_states(&run(3, Status::Done), 3), vec![Done, Done, Done]);
        let runs: Vec<Run> = ["c", "b", "a"].iter().map(|id| Run { id: id.to_string(), ..Run::default() }).collect();
        assert_eq!(number(&runs, "a"), Some(1));
        assert_eq!(number(&runs, "c"), Some(3));
        assert_eq!(number(&runs, "z"), None);
    }

    #[test]
    fn the_hand_off_picks_one_of_several_by_name_or_says_it_cant() {
        let options = vec!["ren".to_string(), "sora".to_string()];
        let names = vec!["Ren".to_string(), "Sora".to_string()];
        assert_eq!(pick(&options, &names, "Fixed nothing yet.\nNext: sora").as_deref(), Some("sora"));
        assert_eq!(pick(&options, &names, "Ren should take the checkout bug.").as_deref(), Some("ren"));
        assert_eq!(pick(&options, &names, "Ren or Sora could.\nNext: Ren").as_deref(), Some("ren"));
        assert_eq!(pick(&options, &names, "Either Ren or Sora."), None);
        assert_eq!(pick(&options, &names, "Nobody named."), None);
        assert_eq!(pick(&options, &names, "the renovation"), None, "whole words only");
    }

    #[test]
    fn a_run_goes_step_by_step_by_mail_to_the_named_worker_then_to_you() {
        let (_dir, company) = company();
        let workflow = weekly();
        crate::workflow::create(&company, &workflow).ok();
        let workflow = crate::workflow::list(&company.path).into_iter().next().unwrap_or(workflow);
        let (mut run, next) = start_now(&company, &workflow).unwrap();
        // Step 1: a task for Reed, with the rule as the brief; nothing mailed yet.
        let Next::Dispatch { worker, project, task, prompt } = next else { panic!("{next:?}") };
        assert_eq!((worker.as_str(), project.as_str()), ("reed", "shop"));
        assert!(prompt.contains("step 1 of 3") && prompt.contains("Last week's orders.") && prompt.contains("`Next: <id>`"), "{prompt}");
        assert!(!company.path.join("mail").exists());
        record_dispatch(&mut run, 7).unwrap();
        // Reed's `done`: the report is the hand-off, mailed to Sora, whom it names.
        let (_, run, next) = step_done(&company, 7, "Top complaint: the CSS of the checkout.\nNext: sora").unwrap().unwrap();
        // The step to start is found again from the run that finished, as it was begun; for no
        // other run, and not once it started.
        let (_, _, again) = pending_after(&company, 7).unwrap();
        assert_eq!(again, next);
        assert!(pending_after(&company, 8).is_none());
        let Next::Dispatch { worker, task: same, prompt, .. } = next else { panic!("{next:?}") };
        assert_eq!((worker.as_str(), same.as_str()), ("sora", task.as_str()));
        assert!(prompt.contains("the CSS of the checkout"), "{prompt}");
        let waiting = mail::waiting(&company.path, &Mailbox::Worker("sora".into()));
        assert_eq!(waiting.len(), 1);
        assert_eq!((waiting[0].from.as_str(), waiting[0].from_name.as_str()), ("dispatch:7", "Reed"));
        assert!(waiting[0].subject.contains("step 2 of 3") && waiting[0].body.contains("CSS"), "{:?}", waiting[0]);
        // Sora's `done`: a step for you, in Needs you.
        let mut run = get(&company.path, &workflow.id, &run.id).unwrap();
        record_dispatch(&mut run, 8).unwrap();
        assert!(pending_after(&company, 7).is_none());
        let (_, run, next) = step_done(&company, 8, "Fixed the button.").unwrap().unwrap();
        let Next::Asked(n) = next else { panic!("{next:?}") };
        assert_eq!(run.status, Status::WaitingYou);
        let asked = approval::get(&company.path, &n.to_string()).unwrap();
        assert_eq!(asked.workflow.as_deref(), Some(format!("{}/{}", workflow.id, run.id).as_str()));
        assert_eq!((asked.body.as_str(), asked.requested_by.as_str()), ("Fixed the button.", "sora"));
        // A step that isn't any run's: nothing.
        assert!(step_done(&company, 99, "x").is_none());
        // Send back: to Sora again, with your note as the hand-off.
        approval::decide(&company.path, &asked, approval::Status::ChangesRequested, Some("Also on mobile."), None).unwrap();
        let moved = on_decisions(&company);
        let (_, run, next) = moved.into_iter().next().unwrap().unwrap();
        let Next::Dispatch { worker, prompt, .. } = next else { panic!("{next:?}") };
        assert_eq!(worker, "sora", "sent back to whoever did the step before");
        assert!(prompt.contains("Also on mobile."), "{prompt}");
        assert_eq!(run.step, 1);
        // Done again, then you approve: the run is done.
        let mut run = get(&company.path, &workflow.id, &run.id).unwrap();
        record_dispatch(&mut run, 9).unwrap();
        let (_, _, next) = step_done(&company, 9, "Fixed on mobile too.").unwrap().unwrap();
        let Next::Asked(n) = next else { panic!("{next:?}") };
        let asked = approval::get(&company.path, &n.to_string()).unwrap();
        approval::decide(&company.path, &asked, approval::Status::Approved, None, None).unwrap();
        let (_, run, next) = on_decisions(&company).into_iter().next().unwrap().unwrap();
        assert_eq!((next, run.status), (Next::Finished, Status::Done));
        assert!(run.ended.is_some());
    }

    #[test]
    fn a_decision_moves_its_run_on_once_however_many_check_at_once() {
        let (_dir, company) = company();
        let workflow = crate::workflow::create(&company, &Workflow { steps: vec![weekly().steps[2].clone(), weekly().steps[0].clone()], ..weekly() }).unwrap();
        let (_, next) = start_now(&company, &workflow).unwrap();
        let Next::Asked(n) = next else { panic!("{next:?}") };
        let asked = approval::get(&company.path, &n.to_string()).unwrap();
        approval::decide(&company.path, &asked, approval::Status::Approved, None, None).unwrap();
        let moved: usize = std::thread::scope(|scope| {
            let checks: Vec<_> = (0..4).map(|_| scope.spawn(|| on_decisions(&company).len())).collect();
            checks.into_iter().map(|check| check.join().unwrap()).sum()
        });
        assert_eq!(moved, 1);
        assert!(!workflow::root(&company.path).join(".decisions.lock").exists());
    }

    #[test]
    fn a_hand_off_that_names_no_one_pauses_and_asks_you() {
        let (_dir, company) = company();
        let workflow = weekly();
        crate::workflow::create(&company, &workflow).ok();
        let workflow = crate::workflow::list(&company.path).into_iter().next().unwrap_or(workflow);
        let (mut run, _) = start_now(&company, &workflow).unwrap();
        record_dispatch(&mut run, 3).unwrap();
        let (_, run, next) = step_done(&company, 3, "Either could do it.").unwrap().unwrap();
        let Next::Asked(n) = next else { panic!("{next:?}") };
        assert_eq!((run.status, run.asking), (Status::Paused, Asking::Pick));
        let asked = approval::get(&company.path, &n.to_string()).unwrap();
        approval::decide(&company.path, &asked, approval::Status::Approved, Some("Give it to Ren."), None).unwrap();
        let (_, _, next) = on_decisions(&company).into_iter().next().unwrap().unwrap();
        assert!(matches!(next, Next::Dispatch { ref worker, .. } if worker == "ren"), "{next:?}");
    }

    #[test]
    fn run_now_needs_a_project_and_a_declined_step_stops_the_run() {
        let (_dir, company) = company();
        let mut workflow = weekly();
        workflow.works_in.project = None;
        assert!(start_now(&company, &workflow).unwrap_err().starts_with("Pick a project"));
        let workflow = Workflow { steps: vec![weekly().steps[2].clone()], ..weekly() };
        let workflow = crate::workflow::create(&company, &workflow).unwrap();
        let (run, next) = start_now(&company, &workflow).unwrap();
        let Next::Asked(n) = next else { panic!("{next:?}") };
        let asked = approval::get(&company.path, &n.to_string()).unwrap();
        approval::decide(&company.path, &asked, approval::Status::Declined, None, None).unwrap();
        let (_, run2, _) = on_decisions(&company).into_iter().next().unwrap().unwrap();
        assert_eq!((run2.id, run2.status), (run.id, Status::Stopped));
        // A finished run with no task is cleared by Storage's rule.
        let finished = finished(&company);
        assert_eq!(finished.len(), 1);
        remove(&finished[0].0).unwrap();
        assert!(list(&company.path, &workflow.id).is_empty());
    }

    #[test]
    fn stopping_a_runs_task_stops_the_run_at_its_step() {
        let (_dir, company) = company();
        let workflow = crate::workflow::create(&company, &weekly()).unwrap();
        let (mut run, _) = start_now(&company, &workflow).unwrap();
        record_dispatch(&mut run, 4).unwrap();
        assert!(reconcile(&company).is_empty(), "a step still working");
        let project = company.projects().into_iter().find(|project| project.id == "shop").unwrap();
        let task = crate::orchestrate::find_task(&project, &[], run.task.as_deref().unwrap()).unwrap();
        assert!(task.title.starts_with("Top complaint · "), "{}", task.title);
        crate::task::set_status(&project, &task, crate::task::TaskStatus::Discarded).unwrap();
        let stopped = reconcile(&company);
        assert_eq!(stopped.len(), 1);
        assert_eq!((stopped[0].status, stopped[0].reason.as_str()), (Status::Stopped, "You stopped its task at step 1."));
        // A failure says which step.
        let (mut other, _) = start_now(&company, &workflow).unwrap();
        fail(&mut other, "ren's agent isn't set up.").unwrap();
        assert_eq!(get(&company.path, &workflow.id, &other.id).unwrap().reason, "Step 1: ren's agent isn't set up");
    }

    #[test]
    fn you_stop_a_run_at_its_step_and_its_approval_leaves_needs_you() {
        let (_dir, company) = company();
        let workflow = crate::workflow::create(&company, &weekly()).unwrap();
        let (mut run, _) = start_now(&company, &workflow).unwrap();
        record_dispatch(&mut run, 4).unwrap();
        assert_eq!(stop(&company.path, &mut run).unwrap(), vec![4], "the step's dispatch, for its session to end");
        let read = get(&company.path, &workflow.id, &run.id).unwrap();
        assert_eq!((read.status, read.reason.as_str()), (Status::Stopped, "You stopped it at step 1."));
        assert!(read.ended.is_some() && read.steps[0].ended.is_some());
        assert!(stop(&company.path, &mut run).is_err(), "a finished run can't be stopped again");
        // `loomfox done` from the ended session no longer moves it on.
        assert!(step_done(&company, 4, "late").is_none());
        // One waiting on you: its approval is declined, so Needs you drops it.
        let mine = Workflow { steps: vec![weekly().steps[2].clone()], ..weekly() };
        let mine = crate::workflow::create(&company, &mine).unwrap();
        let (mut waiting, next) = start_now(&company, &mine).unwrap();
        let Next::Asked(n) = next else { panic!("{next:?}") };
        assert!(stop(&company.path, &mut waiting).unwrap().is_empty());
        assert_eq!(approval::get(&company.path, &n.to_string()).unwrap().status, approval::Status::Declined);
        assert!(on_decisions(&company).is_empty(), "a stopped run isn't moved on by its declined approval");
    }
}
