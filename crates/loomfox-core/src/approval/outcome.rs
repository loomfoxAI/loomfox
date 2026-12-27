//! What came of your answer. It is saved as being carried out before anything is done, and only
//! once all of it is done does the approval say nothing more. So what failed, or was cut short,
//! can be seen, and done again when you say so: never by itself.
//!
//! - Nothing was done: the approval waits for you again, and the try is kept ([`Try`]).
//! - Part of it was done, or Loomfox stopped on the way: your answer stays, with why. [`retry`]
//!   does what is left.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Approval, Kind, Meta, Status, carry_out, changed, dir, edit, edit_locked, get, lock, same_for_action, undecided};
use crate::platform::{self, Running};
use crate::time;

/// What a file says besides [`Outcome`], for a Loomfox from before it: that one reads this line.
/// It drops the outcome when it changes the file, and then the line is what is left.
pub(super) const CANT_TELL: &str = "Loomfox can't tell whether this was carried out. Check before you do it again.";

/// Why an answer's work ended with no word of it (a panic).
const CUT_SHORT: &str = "Something went wrong in Loomfox on the way.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Being carried out by the process below, while that one runs.
    #[default]
    Doing,
    /// It stopped partway, for `reason`.
    Failed,
}

/// Your answer, not carried out to the end (yet).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    #[serde(default)]
    pub state: State,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default)]
    pub started: String,
    /// Who carries it out: a pid, and when that process started, as pids are used again.
    #[serde(default)]
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub born: Option<String>,
    /// The mailboxes a held message goes to, and those that have it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<String>,
}

/// An answer of yours that didn't work.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Try {
    /// Who answered: GOD (you).
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub answer: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub reason: String,
}

/// How far your answer got, worked out as it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carried {
    Done,
    /// A running Loomfox is at it, however long that takes.
    Doing,
    Failed,
    /// The Loomfox that was at it is gone: how far it got isn't known.
    Unknown,
    /// Whether that Loomfox still runs can't be checked.
    CantCheck,
}

/// Why something couldn't be done.
pub(super) enum Stop {
    /// Nothing was changed.
    Nothing(String),
    /// Something was.
    Partway(String),
}

impl Stop {
    pub(super) fn why(self) -> String {
        match self {
            Stop::Nothing(why) | Stop::Partway(why) => why,
        }
    }
}

impl Outcome {
    fn mine() -> Self {
        let pid = std::process::id();
        Outcome { started: time::now(), pid, born: platform::process_born(pid), ..Outcome::default() }
    }

    fn carried(&self) -> Carried {
        match self.state {
            State::Failed => Carried::Failed,
            State::Doing => match platform::still_running(self.pid, self.born.as_deref()) {
                Running::Yes => Carried::Doing,
                Running::No => Carried::Unknown,
                Running::CantTell => Carried::CantCheck,
            },
        }
    }
}

impl Approval {
    /// This request and no other, even one that has its number after its file is deleted.
    pub(crate) fn key(&self) -> String {
        format!("{} {}", self.stem, self.created)
    }

    pub fn carried(&self) -> Carried {
        self.outcome.as_ref().map_or(Carried::Done, Outcome::carried)
    }

    /// Your answer wasn't carried out to the end, and no Loomfox is known to be at it: yours to
    /// look at.
    pub fn unfinished(&self) -> bool {
        !matches!(self.carried(), Carried::Done | Carried::Doing)
    }

    /// Whether [`retry`] may be asked for. Not for a command: the bot that asked was told no, or
    /// went on.
    pub fn can_retry(&self) -> bool {
        self.unfinished() && self.kind != Kind::Access
    }

    /// Whether it is yours to look at now: it waits for your answer, or your answer stopped
    /// short and is yours to try again.
    pub fn needs_you(&self, now: u64) -> bool {
        self.waiting(now) || self.can_retry()
    }
}

/// Stops the program at `point`, for the tests that kill it there. Not in a release build.
#[cfg(debug_assertions)]
pub fn stop_here(point: &str) {
    if std::env::var("LOOMFOX_TEST_STOP_AT").as_deref() == Ok(point) {
        std::process::abort();
    }
}

#[cfg(not(debug_assertions))]
pub fn stop_here(_point: &str) {}

fn being_carried_out(n: u32) -> String {
    format!("Your answer to approval {n} is still being carried out.")
}

/// Records your answer and does what it does by itself (a hire joins, a connector is given).
/// What follows (a held message, the task, telling the one who asked) is left to do: until
/// [`done`] or [`failed`] says so, the approval says it is being carried out.
///
/// The lock is held from the check to the end, so of two answers only the one that stands is
/// carried out.
pub(crate) fn answer(company: &Path, approval: &Approval, status: Status, note: Option<&str>, trash: Option<&Path>) -> Result<Approval, String> {
    if !status.decided() {
        return Err("Decide with approve, request-changes or decline.".into());
    }
    let _lock = lock(&dir(company))?;
    let current = get(company, &approval.n.to_string())?;
    if current.status.decided() {
        let mut why = format!("Approval {} was already decided: {}.", current.n, current.status.label().to_lowercase());
        if current.carried() == Carried::Doing {
            why = format!("{why} It is still being carried out.");
        }
        return Err(why);
    }
    // What you decided on is what is decided: a file changed since then is refused.
    if !same_for_action(approval, &current) {
        return Err(changed(current.n));
    }
    // Allow grants the folder and wakes the bot again; Not now sets it aside (`access_not_now`).
    if current.kind == Kind::Access {
        return Err("An access request is answered with Allow or Not now, in Needs you or the channel.".into());
    }
    let note = note.map(str::trim).filter(|note| !note.is_empty()).map(str::to_string);
    let saved = edit_locked(&current, |meta| {
        undecided(current.n, meta)?;
        // Changed in an editor since, which takes no lock.
        let now = super::from(current.n, current.stem.clone(), meta.clone(), current.body.clone(), current.file.clone());
        if !same_for_action(&now, approval) {
            return Err(changed(current.n));
        }
        meta.status = status;
        meta.decision_note = note;
        meta.decided_at = Some(time::now());
        meta.snoozed_until = None;
        meta.not_started = Some(CANT_TELL.into());
        meta.outcome = Some(Outcome::mine());
        Ok(())
    })?;
    stop_here("answer-saved");
    match carry_out(company, &saved, trash) {
        Ok(()) => Ok(saved),
        Err(Stop::Nothing(why)) => {
            edit_locked(&saved, |meta| {
                put_back(meta, &current, &why);
                Ok(())
            })?;
            Err(why)
        },
        Err(Stop::Partway(why)) => {
            edit_locked(&saved, |meta| {
                stopped(meta, &why);
                Ok(())
            })?;
            Err(why)
        },
    }
}

/// Takes up an unfinished answer again, because you said so: what isn't done yet of what it does
/// by itself, as in [`answer`]. `approval` is what you were shown; one whose state is another by
/// now is refused. `unsure` is that you were told Loomfox can't tell how far it got, and want it
/// anyway.
pub(crate) fn take_up(company: &Path, approval: &Approval, unsure: bool, trash: Option<&Path>) -> Result<Approval, String> {
    let _lock = lock(&dir(company))?;
    let current = get(company, &approval.n.to_string())?;
    if !current.verified {
        return Err(format!("Loomfox has no record of your answer to approval {}, so it doesn't carry it out.", current.n));
    }
    match current.carried() {
        Carried::Done => return Err(format!("There is nothing to try again on approval {}.", current.n)),
        Carried::Doing => return Err(being_carried_out(current.n)),
        _ if !current.can_retry() => return Err("The bot that asked has stopped waiting, so this can't be tried again.".into()),
        Carried::Unknown | Carried::CantCheck if !unsure => return Err(warning(&current).unwrap_or_default()),
        _ => {},
    }
    if (&approval.outcome, &approval.tries) != (&current.outcome, &current.tries) || !same_for_action(approval, &current) {
        return Err(changed(current.n));
    }
    // Claimed before anything is done: whoever comes next finds it being carried out.
    let saved = edit_locked(&current, |meta| {
        let before = meta.outcome.take().unwrap_or_default();
        let reason = if before.state == State::Failed { before.reason.clone() } else { UNKNOWN.into() };
        meta.tries.push(this_try(meta, reason));
        meta.not_started = Some(CANT_TELL.into());
        meta.outcome = Some(Outcome { to: before.to, sent: before.sent, ..Outcome::mine() });
        Ok(())
    })?;
    stop_here("answer-saved");
    carry_out(company, &saved, trash).map_err(|stop| {
        let why = stop.why();
        // What the first try did stays done, so it doesn't go back to waiting.
        let _ = edit_locked(&saved, |meta| {
            stopped(meta, &why);
            Ok(())
        });
        why
    })?;
    Ok(saved)
}

/// The reason kept for a try nobody saw the end of.
const UNKNOWN: &str = "Loomfox stopped on the way.";

/// What to know before trying `item` again, when how far it got isn't known.
pub fn warning(item: &Approval) -> Option<String> {
    let known = match sent_of(item) {
        Some((sent, all)) => format!(" The message is known to have gone to {sent} of {all}."),
        None => String::new(),
    };
    match item.carried() {
        Carried::Unknown => Some(format!("Loomfox stopped while it carried out your answer to approval {}, so it can't tell how far it got.{known} Check before you try again.", item.n)),
        Carried::CantCheck => Some(format!("Loomfox can't check whether your answer to approval {} is still being carried out.{known} Check before you try again.", item.n)),
        _ => None,
    }
}

/// How many have the held message, of how many it goes to.
pub fn sent_of(item: &Approval) -> Option<(usize, usize)> {
    item.outcome.as_ref().filter(|outcome| !outcome.to.is_empty()).map(|outcome| (outcome.sent.len(), outcome.to.len()))
}

fn this_try(meta: &Meta, reason: String) -> Try {
    Try {
        by: crate::fox::GOD.into(),
        at: meta.outcome.as_ref().map(|outcome| outcome.started.clone()).or_else(|| meta.decided_at.clone()).unwrap_or_else(time::now),
        answer: meta.status,
        note: meta.decision_note.clone(),
        reason,
    }
}

/// Nothing was done, so it waits for you as `before`, with the try kept.
fn put_back(meta: &mut Meta, before: &Approval, why: &str) {
    meta.tries.push(this_try(meta, why.to_string()));
    meta.status = before.status;
    meta.snoozed_until = before.snoozed_until.clone();
    meta.decision_note = None;
    meta.decided_at = None;
    meta.not_started = None;
    meta.outcome = None;
}

fn stopped(meta: &mut Meta, why: &str) {
    if let Some(outcome) = meta.outcome.as_mut() {
        outcome.state = State::Failed;
        outcome.reason = why.to_string();
    }
}

/// Whether `meta` is still what `item` took up: nobody else has it.
fn still_mine(meta: &Meta, item: &Approval) -> bool {
    meta.outcome.as_ref().zip(item.outcome.as_ref()).is_some_and(|(now, mine)| (now.pid, &now.born, &now.started) == (mine.pid, &mine.born, &mine.started))
}

/// Your answer is carried out to the end. `why` is why the run that should follow didn't start.
pub fn done(item: &Approval, why: Option<&str>) -> Result<Approval, String> {
    edit(item, |meta| {
        if still_mine(meta, item) {
            meta.outcome = None;
            if meta.not_started.as_deref() == Some(CANT_TELL) {
                meta.not_started = None;
            }
        }
        if let Some(why) = why {
            meta.not_started = Some(why.to_string());
        }
        Ok(())
    })
}

/// Carrying out your answer stopped partway, for `why`.
pub(crate) fn failed(item: &Approval, why: &str) -> Result<Approval, String> {
    edit(item, |meta| {
        if still_mine(meta, item) {
            stopped(meta, why);
        }
        Ok(())
    })
}

/// Nothing of your answer was done after all (`before` is the approval as it was): it waits
/// for you again.
pub(crate) fn undone(item: &Approval, before: &Approval, why: &str) -> Result<Approval, String> {
    edit(item, |meta| {
        if still_mine(meta, item) {
            put_back(meta, before, why);
        }
        Ok(())
    })
}

/// Notes the mailboxes the held message goes to, so trying again means the same ones.
pub(crate) fn goes_to(item: &Approval, boxes: &[String]) -> Result<Approval, String> {
    note(item, |outcome| outcome.to = boxes.to_vec())
}

/// Notes that `mailbox` has the held message.
pub(crate) fn sent_to(item: &Approval, mailbox: &str) -> Result<Approval, String> {
    note(item, |outcome| {
        if !outcome.sent.iter().any(|sent| sent == mailbox) {
            outcome.sent.push(mailbox.to_string());
        }
    })
}

fn note(item: &Approval, change: impl FnOnce(&mut Outcome)) -> Result<Approval, String> {
    edit(item, |meta| {
        if !still_mine(meta, item) {
            return Err(changed(item.n));
        }
        if let Some(outcome) = meta.outcome.as_mut() {
            change(outcome);
        }
        Ok(())
    })
}

/// Being carried out, for as long as this lives: work that ends without a word (a panic) is
/// marked as stopped, or it would read as being carried out until Loomfox quits.
#[derive(Debug)]
pub struct Carrying(Option<Approval>);

impl Carrying {
    /// Nothing to watch when `item` is not being carried out.
    pub fn new(item: &Approval) -> Self {
        Self(item.outcome.is_some().then(|| item.clone()))
    }

    /// It ended, and the approval says how.
    pub fn over(mut self) {
        self.0 = None;
    }
}

impl Drop for Carrying {
    fn drop(&mut self) {
        if let Some(item) = self.0.take() {
            let _ = failed(&item, CUT_SHORT);
        }
    }
}

/// The command request's answer never reached the bot, which was then told no: it says so.
pub(super) fn never_told(meta: &mut Meta) {
    meta.tries.push(this_try(meta, "Loomfox stopped before the bot was told.".into()));
    meta.outcome = None;
    meta.not_started = None;
}

/// A command request being answered.
pub(super) fn telling(meta: &mut Meta) {
    meta.not_started = Some(CANT_TELL.into());
    meta.outcome = Some(Outcome::mine());
}

/// The bot has the answer.
pub(super) fn told(meta: &mut Meta) {
    meta.not_started = None;
    meta.outcome = None;
}

/// The bot couldn't be told, so it waits for you again.
pub(super) fn not_told(meta: &mut Meta, before: &Approval, why: &str) {
    put_back(meta, before, why);
}

/// The bot couldn't be told, and the request couldn't wait for you again: it stays answered, cut
/// short for `why`.
pub(super) fn not_told_and_stuck(meta: &mut Meta, why: &str) {
    stopped(meta, why);
}

#[cfg(test)]
thread_local! {
    /// The point a test makes fail on this thread ([`fault`]).
    pub(super) static FAULT: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Fails at `point` when a test on this thread says so; never outside the tests.
#[cfg(test)]
pub(super) fn fault(point: &str) -> Result<(), String> {
    match FAULT.with_borrow(|points| points.contains(&point)) {
        true => Err(format!("Stopped at {point} for the test.")),
        false => Ok(()),
    }
}

#[cfg(not(test))]
pub(super) fn fault(_point: &str) -> Result<(), String> {
    Ok(())
}
