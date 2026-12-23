//! Tasks a bot's DM answer proposed, for the phone: shown under the answer, made with Make,
//! started one by one with Start. The same ledger the Mac's chat card keeps
//! ([`chat_actions::ledger_dir`], in Loomfox's own state folder), so a press on either is seen
//! on both, and the same checks before a start.

use loomfox_core::Company;
use loomfox_core::chat_actions::{self, Acted, Action, Ledger, Made, Roster, TaskAsk};
use loomfox_core::task::TaskStatus;
use loomfox_core::workflow_chat::Turn;
use loomfox_link::view::{ProposalView, ProposedTask, ShownTask};

/// The ledger of your DM with bot `fox`.
pub fn ledger(company: &Company, fox: &str) -> (Option<std::path::PathBuf>, Ledger) {
    let dir = chat_actions::ledger_dir(&company.path, &format!("dm-{fox}"));
    let ledger = dir.as_deref().map(Ledger::read).unwrap_or_default();
    (dir, ledger)
}

/// What answer `turn` came to: kept with it, or in the ledger by its time.
pub fn acted(turn: &Turn, ledger: &Ledger) -> Option<Acted> {
    turn.acted.clone().or_else(|| ledger.acted.get(&turn.ts).cloned())
}

/// The proposal card for answer `turn`, if it proposed or made tasks.
pub fn proposal(company: &Company, turn: &Turn, ledger: &Ledger) -> Option<ProposalView> {
    let acted = acted(turn, ledger)?;
    let foxes = company.foxes();
    let name = |id: &str| foxes.iter().find(|fox| fox.id == id).map(|fox| fox.name.clone()).unwrap_or_else(|| id.to_string());
    let made = ledger.made_for(&turn.ts, &acted);
    if !made.is_empty() {
        let live: Vec<loomfox_core::dispatch::Run> = loomfox_core::dispatch::list(company).into_iter().filter(|run| run.ended.is_none()).collect();
        let tasks = made
            .iter()
            .map(|one| {
                let waits_for = made_waits_for(made, one, ledger);
                let made = one;
                let (title, brief) = ledger.shown(made);
                let hidden = hides(&title, &brief);
                let (line, can_start) = standing(company, made, ledger, &live);
                ProposedTask {
                    id: made.id.clone(),
                    title,
                    brief,
                    assignee: made.assignee.clone(),
                    assignee_name: name(&made.assignee),
                    project: made.project.clone(),
                    waits_for,
                    line,
                    can_start: can_start && !hidden,
                    hidden,
                }
            })
            .collect();
        return Some(ProposalView { tasks, made: true, error: None });
    }
    if acted.proposed.is_empty() {
        return acted.error.map(|error| ProposalView { error: Some(error), ..ProposalView::default() });
    }
    let tasks = acted
        .proposed
        .iter()
        .map(|ask| ProposedTask {
            id: None,
            title: ask.title.clone(),
            brief: ask.brief.clone(),
            assignee: ask.assignee.clone(),
            assignee_name: name(&ask.assignee),
            project: ask.project.clone(),
            waits_for: ask_waits_for(&acted.proposed, ask),
            line: String::new(),
            can_start: false,
            hidden: hides(&ask.title, &ask.brief),
        })
        .collect();
    Some(ProposalView { tasks, made: false, error: acted.error })
}

/// The titles of the proposed tasks `ask` waits for, as its card draws them.
fn ask_waits_for(asks: &[TaskAsk], ask: &TaskAsk) -> Vec<String> {
    ask.waits_for.iter().filter_map(|n| asks.get(*n)).map(|before| before.title.clone()).collect()
}

/// What made task `one` waits for, as its card draws it: the title of a task made with it, or
/// the id of one made elsewhere.
fn made_waits_for(made: &[Made], one: &Made, ledger: &Ledger) -> Vec<String> {
    one.waits_for
        .iter()
        .map(|id| made.iter().find(|each| each.id.as_deref() == Some(id.as_str())).map(|each| ledger.shown(each).0).unwrap_or_else(|| id.clone()))
        .collect()
}

/// Said when a task's text holds characters that don't print as themselves.
const HIDDEN: &str = "A task here has characters that don't show as themselves. Look at it on your computer and act there.";

/// Whether a task's title or brief holds characters that don't print as themselves, which
/// could hide words the bot would act on: the phone neither makes nor starts it.
fn hides(title: &str, brief: &str) -> bool {
    loomfox_link::visible::hides_anything(title) || loomfox_link::visible::hides_anything(brief)
}

/// Where a made task stands, and whether it may start now: as the Mac's card says it.
fn standing(company: &Company, made: &Made, ledger: &Ledger, live: &[loomfox_core::dispatch::Run]) -> (String, bool) {
    let Some(id) = &made.id else {
        return (format!("Not made: {}", made.error.clone().unwrap_or_default()), false);
    };
    let task = view_task(company, made);
    let status = task.as_ref().map(|task| task.status);
    let running = live.iter().any(|run| run.task.as_deref() == Some(id.as_str()));
    // It waits while a task it waits for isn't done.
    let blocked = made.waits_for.iter().any(|dep| crate::view::find_task(company, dep).is_none_or(|(_, dep)| dep.status != TaskStatus::Done));
    let start = ledger.starts.get(id);
    let held = matches!(start, Some(Err(why)) if why.contains(loomfox_host::summon::HELD));
    let line = match (status, start) {
        (Some(TaskStatus::Review), _) => "In review".to_string(),
        (Some(TaskStatus::Done), _) => "Done".to_string(),
        (Some(TaskStatus::Discarded), _) => "Discarded".to_string(),
        _ if running => "Doing".to_string(),
        (_, Some(Err(_))) if held => "Doing · waits for folder access on your Mac".to_string(),
        (Some(TaskStatus::Doing), _) | (None, Some(Ok(_))) => "Doing".to_string(),
        (_, Some(Err(why))) => format!("Didn't start: {}", why.trim_end_matches('.')),
        _ if blocked => format!("Waits for {}", made.waits_for.join(", ")),
        _ => "In To do".to_string(),
    };
    let todo = status.is_none_or(|status| status == TaskStatus::Todo);
    let starting = made.to_start && start.is_none();
    let can_start = !running && !held && todo && !blocked && !starting && !matches!((status, start), (None, Some(Ok(_))));
    (line, can_start)
}

/// The task a made row names, as the board has it now.
fn view_task(company: &Company, made: &Made) -> Option<loomfox_core::task::Task> {
    let id = made.id.as_deref()?;
    let project = company.projects().into_iter().find(|project| project.id == made.project)?;
    loomfox_core::task::get(&project, &[], id).ok()
}

/// Makes the tasks answer `turn` of bot `fox` proposed, checked again against the company as it
/// is now, and only if they are what the phone showed (`shown`). A time two answers share names
/// neither for sure: refused. Nothing starts.
pub fn make(company: &Company, fox: &str, turn: &str, shown: &[ShownTask]) -> Result<(), String> {
    let (dir, ledger) = ledger(company, fox);
    let dir = dir.ok_or("Loomfox has no state folder here.")?;
    let mut answers = loomfox_core::workflow_chat::turns(&company.path, fox).into_iter().filter(|each| each.ts == turn && !each.yours());
    let answer = answers.next().ok_or("That answer is gone.")?;
    if answers.next().is_some() {
        return Err("Two answers here have the same time. Make these tasks on your computer.".into());
    }
    let acted = acted(&answer, &ledger).ok_or("That answer proposed nothing.")?;
    if !ledger.made_for(turn, &acted).is_empty() {
        return Err("Those tasks are made already.".into());
    }
    if acted.proposed.is_empty() {
        return Err("That answer proposed nothing.".into());
    }
    if acted.proposed.iter().any(|ask| hides(&ask.title, &ask.brief)) {
        return Err(HIDDEN.into());
    }
    let proposed: Vec<ShownTask> = acted
        .proposed
        .iter()
        .map(|ask| ShownTask {
            title: ask.title.clone(),
            brief: ask.brief.clone(),
            assignee: ask.assignee.clone(),
            project_id: ask.project.clone(),
            waits_for: ask_waits_for(&acted.proposed, ask),
        })
        .collect();
    // A task waits for another by title on the card: a title two tasks share names neither.
    let waited: Vec<&TaskAsk> = acted.proposed.iter().flat_map(|ask| ask.waits_for.iter().filter_map(|n| acted.proposed.get(*n))).collect();
    if waited.iter().any(|before| acted.proposed.iter().filter(|each| each.title == before.title).count() > 1) {
        return Err("Two suggested tasks here have the same title. Make these tasks on your computer.".into());
    }
    if proposed != shown {
        return Err("The suggested tasks changed since. Look at them again, then press Make.".into());
    }
    let json = serde_json::json!({ "tasks": acted.proposed.iter().map(|ask: &TaskAsk| serde_json::json!({
        "title": ask.title, "brief": ask.brief, "assignee": ask.assignee, "project": ask.project, "waits_for": ask.waits_for,
    })).collect::<Vec<_>>() });
    let Some(Action::Tasks { tasks }) = chat_actions::parse(&json.to_string(), &Roster::of(company, fox))?.into_iter().next() else {
        return Err("Those tasks can't be made here any more.".into());
    };
    let made = chat_actions::make_tasks(company, fox, &tasks, false);
    chat_actions::record_made(&dir, turn, &made)
}

/// Made task `id` from bot `fox`'s DM, if it may still start as its card shows it: there, still
/// for the same bot, in this company's project, that bot hired and unpaused, and its title and
/// brief unchanged, and `seen` (the phone's row: title, brief, bot, project) what the card says.
/// A changed task's live text is kept in the ledger at `dir`: the card shows it next.
pub fn check(
    company: &Company,
    dir: &std::path::Path,
    ledger: &Ledger,
    fox: &str,
    id: &str,
    seen: &ShownTask,
) -> Result<(Made, loomfox_core::Project, loomfox_core::task::Task), String> {
    let gone = || "That task is gone.".to_string();
    let turns = loomfox_core::workflow_chat::turns(&company.path, fox);
    let (made, waits_for) = turns
        .iter()
        .filter_map(|turn| acted(turn, ledger).map(|acted| ledger.made_for(&turn.ts, &acted).to_vec()))
        .find_map(|all| {
            let one = all.iter().find(|made| made.id.as_deref() == Some(id))?;
            Some((one.clone(), made_waits_for(&all, one, ledger)))
        })
        .ok_or_else(gone)?;
    let roster = Roster::of(company, &made.assignee);
    if !roster.projects.iter().any(|project| project == &made.project) {
        return Err(gone());
    }
    match roster.bots.iter().find(|bot| bot.id == made.assignee) {
        Some(bot) if bot.available => {},
        Some(bot) => return Err(format!("{} is paused.", bot.name)),
        None => return Err(gone()),
    }
    let project = company.projects().into_iter().find(|project| project.id == made.project).ok_or_else(gone)?;
    let task = loomfox_core::task::get(&project, &[], id)?;
    if task.fox.as_deref() != Some(made.assignee.as_str()) {
        return Err("That task is someone else's now.".into());
    }
    let (title, brief) = ledger.shown(&made);
    if hides(&title, &brief) || hides(&task.title, &task.body) {
        return Err(HIDDEN.into());
    }
    let card = ShownTask { title: title.clone(), brief: brief.clone(), assignee: made.assignee.clone(), project_id: made.project.clone(), waits_for };
    if card != *seen {
        return Err("The task changed since. Look at it again, then press Start.".into());
    }
    match ledger.starts.get(id) {
        Some(Err(why)) if why.contains(loomfox_host::summon::HELD) => return Err("It starts once you allow its folder on your Mac.".into()),
        Some(Ok(_)) => return Err("That task has started already.".into()),
        _ => {},
    }
    if task.status != TaskStatus::Todo {
        return Err("That task isn't in To do any more.".into());
    }
    let shown = ledger.shown(&made);
    if (task.title.trim(), task.body.trim()) != (shown.0.trim(), shown.1.trim()) {
        chat_actions::record_live(dir, id, &task.title, &task.body)?;
        return Err("The task changed since. Look at it again, then press Start.".into());
    }
    Ok((made, project, task))
}
