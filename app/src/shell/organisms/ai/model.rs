//! What a bot's turn shows, worked out before anything is drawn: which rows of its run's trace
//! belong to the turn, how they group under its plan's steps, the folded summary ("Ran 6 steps ·
//! 3m 40s"), the line under your message ("Answered in 3m 2s"), a folder ask as a card or, once
//! decided, as a row, a description edit as a diff, and the actions under an answer. Nothing here
//! makes a number up: a value shows only when the run's records have it.

use loomfox_core::run_trace::{Ask, FilesVerb, Item, PlanState, State, Trace};

/// How long something took, as the boards write it: "6s", "1m 12s", "2m", "1h 5m".
pub(in crate::shell) fn elapsed(secs: u64) -> String {
    match secs {
        0..60 => t!("turn.secs", s = secs).into_owned(),
        60..3600 if secs.is_multiple_of(60) => t!("time.minutes", n = secs / 60).into_owned(),
        60..3600 => t!("bot.took_ms", m = secs / 60, s = secs % 60).into_owned(),
        _ if secs % 3600 / 60 == 0 => t!("time.hours", n = secs / 3600).into_owned(),
        _ => t!("bot.took_hm", h = secs / 3600, m = secs % 3600 / 60).into_owned(),
    }
}

/// A count with thousands marked: "1,086".
pub(in crate::shell) fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Whether a row shows in a turn at all: a plan is drawn as the groups it makes, and a search's
/// own call as the sources it found.
pub(in crate::shell) fn shows(item: &Item) -> bool {
    !matches!(item, Item::Plan { .. }) && !matches!(item, Item::Call { tool, .. } if tool == "WebSearch")
}

/// One row of a turn's trace: an item, or a step of its plan with the items done in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Row {
    Item(usize),
    Group { step: usize, items: Vec<usize> },
}

/// Turn `turn`'s rows in order: two or more items in a row done during the same plan step fold
/// under that step; the rest stand alone (a step with one item is that item's row). Without a
/// plan, every item stands alone.
pub(in crate::shell) fn rows(trace: &Trace, turn: usize) -> Vec<Row> {
    let plan = trace.turn_plan(turn).map(<[_]>::len).unwrap_or(0);
    let mut out: Vec<Row> = Vec::new();
    for (ix, item, meta) in trace.turn_items(turn) {
        if !shows(item) {
            continue;
        }
        match meta.step.filter(|step| *step < plan) {
            Some(step) => match out.last_mut() {
                Some(Row::Group { step: last, items }) if *last == step => items.push(ix),
                _ => out.push(Row::Group { step, items: vec![ix] }),
            },
            None => out.push(Row::Item(ix)),
        }
    }
    out.into_iter()
        .map(|row| match row {
            Row::Group { items, .. } if items.len() == 1 => Row::Item(items[0]),
            row => row,
        })
        .collect()
}

/// What one item counts for in "N steps": a call that ran (a command, a page used), and each
/// file read or changed. Thinking is not a step.
fn step_count(item: &Item) -> usize {
    match item {
        Item::Thinking { .. } | Item::Plan { .. } => 0,
        Item::Call { ask: Some(Ask::Denied | Ask::Unanswered | Ask::Refused), .. } => 0,
        Item::Call { .. } => 1,
        // An edit you said no to is no step, as a command you said no to.
        Item::Files { targets, changes, .. } => targets.iter().filter(|target| loomfox_core::run_trace::unmade(changes, target) != Some("denied by you")).count(),
        Item::Sources { sources } => sources.len(),
    }
}

/// The steps in `items` (see [`step_count`]).
pub(in crate::shell) fn steps<'a>(items: impl IntoIterator<Item = &'a Item>) -> usize {
    items.into_iter().filter(|item| shows(item)).map(step_count).sum()
}

/// Where a group of rows stands: running while any runs, failed when any failed, else done.
pub(in crate::shell) fn state_of<'a>(items: impl IntoIterator<Item = &'a Item>) -> State {
    let mut out = State::Done;
    for item in items {
        match item.state() {
            State::Running => return State::Running,
            State::Failed => out = State::Failed,
            State::Stopped if out == State::Done => out = State::Stopped,
            _ => {},
        }
    }
    out
}

/// How a run's program ended, when that is the end of a turn's story: it failed (an error exit,
/// a crash) or it was cut off (its host went, or it stopped mid-turn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum RunEnd {
    Failed,
    Interrupted,
}

impl RunEnd {
    /// From a session's [`outcome`](loomfox_core::usage::Session::outcome); None for one that
    /// ended well or still runs.
    pub(in crate::shell) fn of(outcome: &str) -> Option<RunEnd> {
        match outcome {
            failed if failed.starts_with("failed") => Some(RunEnd::Failed),
            "interrupted" | "stopped" => Some(RunEnd::Interrupted),
            _ => None,
        }
    }
}

/// Where a whole turn stands, for its folded line: running while it runs; done once it answered,
/// whatever its steps did (a failed step keeps its own red row, see [`failed_steps`]). Without an
/// answer: what its run's end says when this is the run's last turn (`end`), failed when its
/// last step failed (the turn ended on the error), stopped when a step never finished, else done.
/// Never failed for one failed command inside a turn that went on and answered.
pub(in crate::shell) fn turn_state<'a>(items: impl IntoIterator<Item = &'a Item>, running: bool, answered: bool, end: Option<RunEnd>) -> State {
    if running {
        return State::Running;
    }
    if answered {
        return State::Done;
    }
    match end {
        Some(RunEnd::Failed) => return State::Failed,
        Some(RunEnd::Interrupted) => return State::Stopped,
        None => {},
    }
    let steps: Vec<&Item> = items.into_iter().filter(|item| shows(item) && step_count(item) > 0).collect();
    match steps.last().map(|item| item.state()) {
        Some(State::Failed) => State::Failed,
        _ if steps.iter().any(|item| matches!(item.state(), State::Running | State::Stopped)) => State::Stopped,
        _ => State::Done,
    }
}

/// The steps in `items` that failed (each counted as in [`steps`]); of an edits row, only the
/// files whose edits failed.
pub(in crate::shell) fn failed_steps<'a>(items: impl IntoIterator<Item = &'a Item>) -> usize {
    let failed = |item: &Item| match item {
        Item::Files { targets, changes, .. } if !changes.is_empty() => targets.iter().filter(|target| loomfox_core::run_trace::unmade(changes, target) == Some("failed")).count(),
        item => step_count(item),
    };
    items.into_iter().filter(|item| shows(item) && item.state() == State::Failed).map(failed).sum()
}

/// A folded turn line's dim words after its label: how many of its steps failed, "interrupted"
/// for a turn cut off, then how long it took ("1 failed · 12s").
pub(in crate::shell) fn line_dim(failed: usize, state: State, took: Option<String>) -> Option<String> {
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(t!("turn.failed_n", n = failed).into_owned());
    }
    if state == State::Stopped {
        parts.push(t!("turn.interrupted").to_string());
    }
    parts.extend(took);
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// What Copy gives for one turn: its steps, everything (steps, answer, status line), and how
/// many steps that is (counted as the folded line counts them, see [`steps`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Copied {
    pub steps: String,
    pub all: String,
    pub count: usize,
}

impl Copied {
    /// The toast after a copy: "Copied 31 steps".
    pub(in crate::shell) fn said(&self, what: &str) -> String {
        match what {
            "answer" => t!("turn.copied_answer").to_string(),
            "steps" => t!("turn.copied_steps", steps = crate::i18n::count(self.count, "turn.steps")).into_owned(),
            _ => t!("turn.copied_both", steps = crate::i18n::count(self.count, "turn.steps")).into_owned(),
        }
    }
}

/// Turn `turn`'s steps as text for a bug report (every turn when None), each on its own, folded
/// ones too: its number, kind (Thought, Ran, Read, Edited, …), when, how it ended, its exit code
/// and time, the whole command and its output (both ends of a long one, with what was cut).
/// `all` adds the answer and `status` ("Wren · claude · claude-opus-5-5 · session 1 · Run 10 ·
/// 623k tokens · $0.68 · done").
pub(in crate::shell) fn turn_copy(trace: &Trace, turn: Option<usize>, answer: &str, status: &str) -> Copied {
    let at = |secs: u64| loomfox_core::time::rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs));
    let picked: Vec<(usize, &Item)> = trace
        .items
        .iter()
        .enumerate()
        .filter(|(ix, _)| turn.is_none_or(|turn| trace.meta.get(*ix).is_some_and(|meta| meta.turn == turn)))
        .collect();
    let count = steps(picked.iter().map(|(_, item)| *item));
    let failed = failed_steps(picked.iter().map(|(_, item)| *item));
    let mut entries = Vec::new();
    for (n, (ix, item)) in picked.iter().enumerate() {
        let meta = trace.meta.get(*ix);
        let mut head = vec![format!("{}.", n + 1)];
        let mut body: Vec<String> = Vec::new();
        let ended = |state: State| match state {
            State::Running => "still running",
            State::Done => "done",
            State::Failed => "failed",
            State::Stopped => "stopped",
        };
        match item {
            Item::Thinking { secs, text, .. } => {
                head.push("Thought".to_string());
                head.extend(meta.and_then(|meta| meta.at).map(at));
                head.extend(secs.map(|secs| format!("{secs}s")));
                if !text.trim().is_empty() {
                    body.push(text.trim_end().to_string());
                }
            },
            Item::Call { id, tool, target, description, secs, output, state, ask, log, exit, .. } => {
                let unrun = matches!(ask, Some(Ask::Denied | Ask::Unanswered | Ask::Refused));
                head.push(if unrun { "Asked to run".to_string() } else if tool == "Bash" { "Ran".to_string() } else { tool.clone() });
                head.extend(meta.and_then(|meta| meta.at).map(at));
                head.push(match ask {
                    Some(Ask::Denied) => "denied by you".to_string(),
                    Some(Ask::Unanswered) => "not answered".to_string(),
                    Some(Ask::Refused) => "refused by Loomfox".to_string(),
                    _ => ended(*state).to_string(),
                });
                let text = log.as_deref().or(output.as_deref()).map(str::trim_end).filter(|text| !text.trim().is_empty());
                // Claude Code's result begins "Exit code N" instead of saying it apart.
                let code = exit.or_else(|| text.and_then(|text| text.strip_prefix("Exit code ")).and_then(|rest| rest.split_whitespace().next()).and_then(|code| code.parse().ok()));
                head.extend(code.map(|code| format!("exit {code}")));
                head.extend(secs.filter(|secs| *secs > 0).map(elapsed));
                if let Some(said) = description {
                    body.push(said.clone());
                }
                let command = trace.commands.get(id).map(String::as_str).unwrap_or(target);
                let mut block = vec!["```".to_string(), if tool == "Bash" { format!("$ {command}") } else { command.to_string() }];
                if !matches!(ask, Some(Ask::Denied | Ask::Unanswered | Ask::Refused)) {
                    block.push(text.unwrap_or("(no output)").to_string());
                }
                block.push("```".to_string());
                body.push(block.join("\n"));
            },
            Item::Files { verb, targets, state, changes } => {
                head.push(if *verb == FilesVerb::Read { "Read" } else { "Edited" }.to_string());
                head.extend(meta.and_then(|meta| meta.at).map(at));
                head.push(ended(*state).to_string());
                head.extend(meta.and_then(|meta| meta.lines).filter(|(added, removed)| added + removed > 0).map(|(added, removed)| format!("+{added} −{removed}")));
                body.extend(targets.iter().map(|target| match loomfox_core::run_trace::unmade(changes, target) {
                    Some(how) => format!("- {target} ({how})"),
                    None => format!("- {target}"),
                }));
            },
            Item::Plan { .. } | Item::Sources { .. } => {
                let log = item.log();
                let mut lines = log.lines();
                head.push(lines.next().unwrap_or_default().to_string());
                head.extend(meta.and_then(|meta| meta.at).map(at));
                body.extend(lines.map(str::to_string));
            },
        }
        let mut entry = head.join(" · ").replacen(". · ", ". ", 1);
        for part in body {
            entry.push('\n');
            entry.push_str(&part);
        }
        entries.push(entry);
    }
    let plural = crate::shell::templates::companies::plural;
    let mut summary = plural(count, "step", "steps");
    if failed > 0 {
        summary.push_str(&format!(" · {failed} failed"));
    }
    let listed = if entries.is_empty() { "No steps recorded.".to_string() } else { entries.join("\n\n") };
    let steps_text = format!("{summary}\n\n{listed}\n\n{status}").trim_end().to_string();
    let answer = answer.trim();
    let all = if answer.is_empty() { steps_text.clone() } else { format!("{summary}\n\n{listed}\n\nAnswer:\n{answer}\n\n{status}").trim_end().to_string() };
    Copied { steps: steps_text, all, count }
}

/// The line that ends a copy: who answered, with what, in which session and run, what it cost,
/// how it ended. Parts nobody recorded are left out.
pub(in crate::shell) fn copy_status(parts: &[Option<String>]) -> String {
    parts.iter().flatten().filter(|part| !part.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

/// A plan step's group: its title (as it runs, or as written), the state of what was done in it.
pub(in crate::shell) fn group_title(trace: &Trace, turn: usize, step: usize, running: bool) -> String {
    let Some(plan) = trace.turn_plan(turn).and_then(|plan| plan.get(step)) else { return String::new() };
    match (&plan.active, running && plan.state == PlanState::InProgress) {
        (Some(active), true) => active.clone(),
        _ => plan.text.clone(),
    }
}

/// How long turn `turn` took, in seconds: to `answered` (its answer in the chat) when there is one,
/// else to the end of its last row (a call's own time when it says one). None before any row.
pub(in crate::shell) fn turn_took(trace: &Trace, turn: usize, answered: Option<u64>) -> Option<u64> {
    let start = *trace.turns.get(turn)?;
    let end = match answered {
        Some(at) => at,
        None => trace
            .turn_items(turn)
            .filter_map(|(_, item, meta)| {
                let took = match item {
                    Item::Call { secs, .. } => secs.unwrap_or(0),
                    _ => 0,
                };
                meta.at.map(|at| at + took)
            })
            .max()?,
    };
    Some(end.saturating_sub(start)).filter(|secs| *secs > 0)
}

/// A turn folded to one line: "Ran 6 steps" and "3m 40s"; "Ran 1 step"; with nothing run,
/// "Thought for 6s" when it thought, "Answered" when it answered, else "Worked". Running:
/// "Running 2 steps", or "Working" before its first step.
pub(in crate::shell) fn summary(steps: usize, took: Option<u64>, state: State, answered: bool, thought: Option<u64>) -> (String, Option<String>) {
    let plural = |n: usize, _: &str, _: &str| crate::i18n::count(n, "turn.steps");
    let label = match (state, steps) {
        (State::Running, 0) => t!("turn.working").to_string(),
        (State::Running, n) => t!("turn.running", steps = plural(n, "step", "steps")).into_owned(),
        (_, 0) => match thought.filter(|secs| *secs > 0) {
            Some(secs) => t!("turn.thought_for", time = elapsed(secs)).into_owned(),
            None if answered => t!("turn.answered").to_string(),
            None => t!("turn.worked").to_string(),
        },
        (_, n) => t!("turn.ran", steps = plural(n, "step", "steps")).into_owned(),
    };
    (label, took.map(elapsed))
}

/// Which of `starts` (ascending) an event at `at` falls after: the last one at or before it.
/// None before the first.
pub(in crate::shell) fn window_of(starts: &[u64], at: u64) -> Option<usize> {
    starts.iter().rposition(|start| *start <= at)
}

/// Whether a row opens by itself: running work with something to show and every failure open,
/// done work folded (see [`Item::open`]); a test run opens when a test failed.
pub(in crate::shell) fn opens(item: &Item) -> bool {
    match item {
        Item::Call { tests: Some(tests), state: State::Done | State::Failed, .. } => tests.failed > 0,
        _ => item.open(),
    }
}

/// An edits row's words: "Edited <file>" for one file ("Edited 3 files" for more), "+6 −2" when
/// the calls said what they changed.
pub(in crate::shell) fn edit_words(targets: &[String], lines: Option<(usize, usize)>, running: bool) -> (String, Option<String>, Option<String>) {
    let verb = if running { t!("turn.editing").to_string() } else { t!("turn.edited").to_string() };
    let (bold, mono) = match targets {
        [one] => (verb, Some(one.clone())),
        many => (t!(if running { "turn.editing_n" } else { "turn.edited_n" }, files = crate::i18n::count(many.len(), "turn.files")).into_owned(), None),
    };
    let dim = lines.filter(|(added, removed)| added + removed > 0).map(|(added, removed)| format!("+{added} −{removed}"));
    (bold, mono, dim)
}

/// A read row's words: "Read <file>" for one, "Read 3 files" for more.
pub(in crate::shell) fn read_words(targets: &[String], running: bool) -> (String, Option<String>) {
    let verb = if running { t!("turn.reading").to_string() } else { t!("turn.read").to_string() };
    match targets {
        [one] => (verb, Some(one.clone())),
        many => (t!(if running { "turn.reading_n" } else { "turn.read_n" }, files = crate::i18n::count(many.len(), "turn.files")).into_owned(), None),
    }
}

/// The verb for a files row.
/// A call's row words: what it does or did first, then the command or what it is about (`shown`;
/// empty while the agent hasn't said, so "Running a command"), then how it ended, dim. Never
/// a negative first: "Ran cargo test · stopped", "Asked to run rm -rf dist · denied by you".
/// Why Loomfox refused a call itself, in its own words: one too long to show you whole is never
/// asked about. Only what the trace's parser marked so ([`Ask::Refused`], from a Claude Code
/// call's whole result), never from the text shown. None for anything else.
pub(in crate::shell) fn refused(state: State, ask: Option<Ask>) -> Option<&'static str> {
    (state == State::Failed && ask == Some(Ask::Refused)).then_some(loomfox_core::approval::command::TOO_LONG)
}

pub(in crate::shell) fn call_words(tool: &str, shown: &str, state: State, ask: Option<Ask>, took: Option<String>) -> (String, Option<String>, Option<String>) {
    let shown = shown.trim();
    let command = tool == "Bash";
    // Nothing to name yet: the kind of step (its tool) stands for it.
    let what = || if command { "a command".to_string() } else { tool.to_string() };
    let (verb, dim) = match (state, ask) {
        (_, Some(Ask::Denied)) => ("Asked to run", Some("denied by you".to_string())),
        // Nobody answered before the run ended: it didn't run, and nobody said no.
        (_, Some(Ask::Unanswered)) => ("Asked to run", Some("not answered".to_string())),
        (_, Some(Ask::Refused)) => ("Asked to run", Some("refused by Loomfox".to_string())),
        (State::Running, _) => ("Running", None),
        (State::Failed, _) => ("Ran", Some("failed".to_string())),
        (State::Stopped, _) => ("Ran", Some("stopped".to_string())),
        (State::Done, Some(Ask::Approved)) => ("Ran", Some("approved by you".to_string())),
        (State::Done, _) => ("Ran", took),
    };
    if shown.is_empty() || shown == tool {
        return (format!("{verb} {}", what()), None, dim);
    }
    (verb.to_string(), Some(shown.to_string()), dim)
}

pub(in crate::shell) fn files_words(verb: FilesVerb, targets: &[String], lines: Option<(usize, usize)>, running: bool) -> (String, Option<String>, Option<String>) {
    match verb {
        FilesVerb::Read => {
            let (bold, mono) = read_words(targets, running);
            (bold, mono, None)
        },
        FilesVerb::Edit => edit_words(targets, lines, running),
    }
}

/// The line under a message you sent once the bot answered: "Answered in 3m 2s" (from your
/// message to its answer in the chat). None when its answer came no later than your message.
pub(in crate::shell) fn answered_words(sent: u64, answer: u64) -> Option<String> {
    (answer > sent).then(|| t!("turn.answered_in", time = elapsed(answer - sent)).into_owned())
}

/// A folder ask on the page: a card with Not now and Allow while it waits, a row once you
/// decided ("Allowed to work in #contribution’s folder", "by you · 06:04").
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum AccessShown {
    Card { title: String, line: String },
    Row { words: String, dim: String, allowed: bool },
}

/// How a folder ask for bot `name` in `place` shows: waiting (`decided` None) or decided at
/// `decided` (`allowed` or not), its time as `clock` writes it.
pub(in crate::shell) fn access_shown(name: &str, agent: &str, place: &str, decided: Option<(bool, String)>) -> AccessShown {
    let folder = if place.is_empty() { t!("turn.its_folder").to_string() } else { t!("turn.folder_of", place = place).into_owned() };
    match decided {
        None => AccessShown::Card {
            title: t!("turn.let_work", name = name, folder = folder).into_owned(),
            line: t!("turn.asked_files", agent = agent).into_owned(),
        },
        Some((true, at)) => AccessShown::Row { words: t!("turn.allowed_in", folder = folder).into_owned(), dim: t!("turn.by_you", at = at).into_owned(), allowed: true },
        Some((false, at)) => AccessShown::Row { words: t!("turn.not_allowed_in", folder = folder).into_owned(), dim: t!("turn.by_you", at = at).into_owned(), allowed: false },
    }
}

/// A description or title change as lines: `-` went, `+` came, ` ` stayed; and its count in
/// words ("1 line changed, 1 added").
pub(in crate::shell) fn edit_diff(before: &str, after: &str) -> (Vec<(char, String)>, String) {
    let lines = line_diff(before, after);
    let (mut removed, mut added) = (0usize, 0usize);
    for (mark, _) in &lines {
        match mark {
            '-' => removed += 1,
            '+' => added += 1,
            _ => {},
        }
    }
    let changed = removed.min(added);
    let (added, removed) = (added - changed, removed - changed);
    let mut parts = Vec::new();
    if changed > 0 {
        parts.push(t!("turn.lines_changed", lines = crate::i18n::count(changed, "turn.lines")).into_owned());
    }
    for (n, word) in [(added, "added"), (removed, "removed")] {
        if n > 0 {
            parts.push({ let (full, short) = (format!("turn.lines_{word}"), format!("turn.n_{word}")); if parts.is_empty() { t!(&full, lines = crate::i18n::count(n, "turn.lines")).into_owned() } else { t!(&short, n = n).into_owned() } });
        }
    }
    let words = if parts.is_empty() { t!("turn.no_change").to_string() } else { parts.join(", ") };
    (lines, words)
}

/// The longest run of lines both have, then what went and what came around it.
fn line_diff(before: &str, after: &str) -> Vec<(char, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let mut same = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            same[i][j] = if a[i] == b[j] { same[i + 1][j + 1] + 1 } else { same[i + 1][j].max(same[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push((' ', a[i].to_string()));
            (i, j) = (i + 1, j + 1);
        } else if i < a.len() && (j == b.len() || same[i + 1][j] >= same[i][j + 1]) {
            out.push(('-', a[i].to_string()));
            i += 1;
        } else {
            out.push(('+', b[j].to_string()));
            j += 1;
        }
    }
    out
}

/// The buttons under a bot's answer, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Action {
    Copy,
    Good,
    Bad,
    Retry,
}

impl Action {
    /// Its tooltip.
    pub fn tip(self) -> &'static str {
        match self {
            Action::Copy => "Copy",
            Action::Good => "Good response",
            Action::Bad => "Bad response",
            Action::Retry => "Retry",
        }
    }

    /// Its tooltip as shown, in the app's language ([`Action::tip`] stays English for probe ids).
    pub fn label(self) -> String {
        match self {
            Action::Copy => t!("turn.copy").into_owned(),
            Action::Good => t!("turn.good").into_owned(),
            Action::Bad => t!("turn.bad").into_owned(),
            Action::Retry => t!("turn.retry").into_owned(),
        }
    }
}

/// A chip under the bots' answers that sends in one click: only from what they said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Suggestion {
    /// A task an answer names that hasn't started: start it with its bot (`fox`).
    Start { id: String, fox: String },
    /// The newest answer (post `post`) made into a task.
    MakeTask { post: String },
}

/// The chips under a thread's answers (`(post id, text)` of each bot answer, oldest first):
/// "Start OPN-1 with Theo" for each task they name that `unstarted` knows (its bot, while it
/// hasn't started), first named first, at most two; then "Make this a task" for the newest,
/// unless `tasked` says it already has its task (made from it, or one it names that is under
/// way). Nothing when there are no answers.
pub(in crate::shell) fn suggestions(answers: &[(&str, &str)], unstarted: &dyn Fn(&str) -> Option<String>, tasked: &dyn Fn(&str, &str) -> bool) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    for (_, text) in answers {
        for id in loomfox_core::channel::task_ids(text) {
            if out.len() < 2
                && !out.iter().any(|chip| matches!(chip, Suggestion::Start { id: named, .. } if *named == id))
                && let Some(fox) = unstarted(&id)
            {
                out.push(Suggestion::Start { id, fox });
            }
        }
    }
    if let Some((post, _)) = answers.last().filter(|(post, text)| !tasked(post, text)) {
        out.push(Suggestion::MakeTask { post: post.to_string() });
    }
    out
}

/// The newest rating of the answer at `answer` among `events` (oldest first): a `rated` line's
/// detail is "good <ts> [session]", "bad …" or "cleared …"; cleared is none.
pub(in crate::shell) fn rating<'a>(events: impl DoubleEndedIterator<Item = &'a loomfox_core::activity::Event>, answer: &str) -> Option<bool> {
    let word = events.rev().find_map(|event| {
        if event.verb != loomfox_core::activity::verb::RATED {
            return None;
        }
        let mut words = event.detail.as_deref()?.split_whitespace();
        let (word, ts) = (words.next()?, words.next()?);
        (ts == answer).then_some(word)
    })?;
    match word {
        "good" => Some(true),
        "bad" => Some(false),
        _ => None,
    }
}

/// The commits a turn's own `git commit` calls made, oldest first: (short sha, subject).
pub(in crate::shell) fn checkpoints<'a>(items: impl IntoIterator<Item = &'a Item>) -> Vec<(String, String)> {
    items
        .into_iter()
        .filter_map(|item| match item {
            Item::Call { tool, target, output, log, state: State::Done, .. } if tool == "Bash" && target.contains("git commit") => {
                log.as_deref().or(output.as_deref()).and_then(loomfox_core::checkpoint::committed)
            },
            _ => None,
        })
        .collect()
}

/// What the row under an answer offers: Copy once there is text, Good and Bad once the turn is
/// over, Retry only on the latest turn when there is a message of yours to send again. While the
/// turn runs, nothing (its working row is there instead).
pub(in crate::shell) fn actions(has_text: bool, running: bool, latest: bool, can_retry: bool) -> Vec<Action> {
    if running {
        return Vec::new();
    }
    let mut out = Vec::new();
    if has_text {
        out.push(Action::Copy);
    }
    out.extend([Action::Good, Action::Bad]);
    if latest && can_retry {
        out.push(Action::Retry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use loomfox_core::run_trace::{Meta, PlanStep};

    /// One failed edit among made ones, and one you said no to: only the failed one failed, and
    /// the one you denied is no step.
    #[test]
    fn an_edits_row_counts_its_own_failures() {
        let edit = |id: &str, file: &str| serde_json::json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": "Edit", "input": {"file_path": file, "old_string": "a", "new_string": "b"}}]}});
        let ended = |id: &str, said: &str, error: bool| serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": said, "is_error": error}]}});
        let denied = "The user doesn't want to proceed with this tool use.";
        let text: Vec<String> = [edit("1", "a.rs"), ended("1", "ok", false), edit("2", "b.rs"), ended("2", denied, true), edit("3", "c.rs"), ended("3", "File has not been read yet.", true)].iter().map(|line| line.to_string()).collect();
        let trace = loomfox_core::run_trace::read(&text.join("\n"), &[], false);
        assert_eq!((trace.items.len(), steps(&trace.items), failed_steps(&trace.items)), (1, 2, 1));
    }

    #[test]
    fn a_call_row_says_what_it_does_or_did_first() {
        let words = |state, ask, shown: &str| call_words("Bash", shown, state, ask, Some("3s".into()));
        let some = |text: &str| Some(text.to_string());
        let cmd = "sed -n 340,366p docs/cli.md";
        assert_eq!(words(State::Running, None, cmd), ("Running".into(), some(cmd), None));
        assert_eq!(words(State::Done, None, cmd), ("Ran".into(), some(cmd), some("3s")));
        assert_eq!(words(State::Done, Some(Ask::Approved), cmd), ("Ran".into(), some(cmd), some("approved by you")));
        assert_eq!(words(State::Failed, None, cmd), ("Ran".into(), some(cmd), some("failed")));
        assert_eq!(words(State::Stopped, None, cmd), ("Ran".into(), some(cmd), some("stopped")));
        assert_eq!(words(State::Done, Some(Ask::Denied), cmd), ("Asked to run".into(), some(cmd), some("denied by you")));
        assert_eq!(words(State::Stopped, Some(Ask::Unanswered), cmd), ("Asked to run".into(), some(cmd), some("not answered")));
        // Refused by Loomfox itself: said so, with why, never "Ran … failed".
        let too_long = loomfox_core::approval::command::TOO_LONG;
        // Only as the parser marked it, never from the text.
        assert_eq!(refused(State::Failed, Some(Ask::Refused)), Some(too_long));
        assert_eq!(refused(State::Failed, None), None);
        assert_eq!(refused(State::Failed, Some(Ask::Approved)), None, "you allowed it");
        assert_eq!(refused(State::Done, Some(Ask::Refused)), None, "only a call that didn't run");
        // No command known yet: never a bare "…".
        assert_eq!(words(State::Running, None, ""), ("Running a command".into(), None, None));
        assert_eq!(words(State::Running, None, "  "), ("Running a command".into(), None, None));
        assert_eq!(call_words("write_stdin", "write_stdin", State::Running, None, None), ("Running write_stdin".into(), None, None));
        for state in [State::Running, State::Done, State::Failed, State::Stopped] {
            for ask in [None, Some(Ask::Approved), Some(Ask::Denied), Some(Ask::Unanswered)] {
                let (bold, _, _) = words(state, ask, cmd);
                assert!(!bold.starts_with("Didn") && !bold.starts_with("Failed") && !bold.starts_with("Not"), "{bold}");
            }
        }
    }

    fn call(target: &str, state: State) -> Item {
        Item::Call {
            id: target.into(),
            tool: "Bash".into(),
            target: target.into(),
            description: None,
            secs: Some(72),
            output: Some("ok".into()),
            state,
            ask: None,
            tests: None,
            log: None,
            exit: None,
        }
    }

    fn trace(items: Vec<(Item, usize, Option<usize>)>, plan: Option<Vec<PlanStep>>) -> Trace {
        let mut trace = Trace { turns: vec![1000, 2000], ..Default::default() };
        if let Some(steps) = plan {
            trace.items.push(Item::Plan { steps });
            trace.meta.push(Meta { at: Some(2001), turn: 1, step: None, lines: None });
        }
        for (n, (item, turn, step)) in items.into_iter().enumerate() {
            trace.items.push(item);
            trace.meta.push(Meta { at: Some(1000 * (turn as u64 + 1) + 10 * n as u64), turn, step, lines: None });
        }
        trace
    }

    fn step(text: &str, active: &str, state: PlanState) -> PlanStep {
        PlanStep { text: text.into(), active: Some(active.into()), state }
    }

    #[test]
    fn a_turns_rows_group_under_the_plan_step_they_ran_in() {
        let plan = vec![step("Set up a clean clone", "Setting up a clean clone", PlanState::Completed), step("Run the tests", "Running the tests", PlanState::InProgress)];
        let t = trace(
            vec![
                (call("gh search repos", State::Done), 0, None),
                (Item::Thinking { secs: Some(6), text: String::new(), state: State::Done }, 1, None),
                (call("git clone --depth 1 github.com/biomejs/biome", State::Done), 1, Some(0)),
                (Item::Files { verb: FilesVerb::Read, targets: vec!["CONTRIBUTING.md".into()], state: State::Done, changes: vec![] }, 1, Some(0)),
                (call("cargo test -p biome_js_formatter", State::Running), 1, Some(1)),
            ],
            Some(plan),
        );
        let rows = rows(&t, 1);
        // The plan row itself is item 0: drawn only as its groups.
        // A step with one item is that item's own row.
        assert_eq!(rows, [Row::Item(2), Row::Group { step: 0, items: vec![3, 4] }, Row::Item(5)]);
        assert_eq!(group_title(&t, 1, 0, true), "Set up a clean clone");
        assert_eq!(group_title(&t, 1, 1, true), "Running the tests");
        assert_eq!(group_title(&t, 1, 1, false), "Run the tests");
        // The earlier turn has its own rows only.
        assert_eq!(super::rows(&t, 0), [Row::Item(1)]);
    }

    #[test]
    fn a_turns_state_and_folded_summary_follow_its_rows() {
        let t = trace(
            vec![
                (Item::Thinking { secs: Some(6), text: String::new(), state: State::Done }, 0, None),
                (call("cargo build", State::Done), 0, None),
                (Item::Files { verb: FilesVerb::Read, targets: vec!["a.rs".into(), "b.rs".into()], state: State::Done, changes: vec![] }, 0, None),
            ],
            None,
        );
        let items: Vec<&Item> = t.turn_items(0).map(|(_, item, _)| item).collect();
        assert_eq!(steps(items.iter().copied()), 3, "a command and two files; thinking is not a step");
        assert_eq!(state_of(items.iter().copied()), State::Done);
        // To its answer when it has one, else to its last call's end (10s in, ran 72s).
        assert_eq!(turn_took(&t, 0, Some(1220)), Some(220));
        assert_eq!(turn_took(&t, 0, None), Some(82));
        assert_eq!(summary(6, Some(220), State::Done, true, None), ("Ran 6 steps".to_string(), Some("3m 40s".to_string())));
        assert_eq!(summary(1, None, State::Done, true, None).0, "Ran 1 step");
        assert_eq!(summary(2, Some(22), State::Running, false, None), ("Running 2 steps".to_string(), Some("22s".to_string())));
        assert_eq!(summary(0, None, State::Done, true, Some(6)).0, "Thought for 6s");
        assert_eq!(summary(0, None, State::Done, true, None).0, "Answered");
        assert_eq!(summary(0, None, State::Done, false, None).0, "Worked", "no answer in the chat: never Answered");
        // A message or edit goes to the turn it came after.
        assert_eq!(window_of(&[100, 200, 300], 250), Some(1));
        assert_eq!(window_of(&[100, 200, 300], 300), Some(2));
        assert_eq!(window_of(&[100, 200, 300], 50), None);
        // A failure anywhere makes the group failed; a running row makes it running.
        let failed = [call("a", State::Done), call("b", State::Failed)];
        assert_eq!(state_of(failed.iter()), State::Failed);
        let running = [call("a", State::Failed), call("b", State::Running)];
        assert_eq!(state_of(running.iter()), State::Running);
    }

    #[test]
    fn an_answered_turn_is_done_though_a_step_in_it_failed() {
        let think = Item::Thinking { secs: Some(2), text: String::new(), state: State::Done };
        let one_failed = [think.clone(), call("cat notes.md", State::Failed), call("loomfox task --help", State::Done)];
        // It answered: done, its failed step counted in muted words, never a red line.
        assert_eq!(turn_state(one_failed.iter(), false, true, None), State::Done);
        assert_eq!(failed_steps(one_failed.iter()), 1);
        assert_eq!(line_dim(1, State::Done, Some("12s".into())).as_deref(), Some("1 failed · 12s"));
        assert_eq!(line_dim(0, State::Done, Some("12s".into())).as_deref(), Some("12s"));
        // Answered, then its program went (host restart, killed): still done, never failed.
        assert_eq!(turn_state(one_failed.iter(), false, true, Some(RunEnd::Interrupted)), State::Done);
        assert_eq!(turn_state(one_failed.iter(), false, true, Some(RunEnd::Failed)), State::Done);
        // No answer and its run failed (an error exit, a crash): failed.
        assert_eq!(turn_state([call("a", State::Done)].iter(), false, false, Some(RunEnd::Failed)), State::Failed);
        // No answer and cut off: interrupted, not failed.
        assert_eq!(turn_state([call("a", State::Done)].iter(), false, false, Some(RunEnd::Interrupted)), State::Stopped);
        assert_eq!(line_dim(0, State::Stopped, None).as_deref(), Some("interrupted"));
        // No answer, ended on an error: failed; a failure it went on from: done.
        assert_eq!(turn_state([call("a", State::Done), call("b", State::Failed)].iter(), false, false, None), State::Failed);
        assert_eq!(turn_state([call("a", State::Failed), call("b", State::Done), think].iter(), false, false, None), State::Done);
        // A step that never finished: stopped. Running wins over all.
        assert_eq!(turn_state([call("a", State::Running)].iter(), false, false, None), State::Stopped);
        assert_eq!(turn_state(one_failed.iter(), true, true, None), State::Running);
        // The run's end, from its session's outcome.
        assert_eq!(RunEnd::of("failed (exit 1)"), Some(RunEnd::Failed));
        assert_eq!(RunEnd::of("failed"), Some(RunEnd::Failed));
        assert_eq!(RunEnd::of("interrupted"), Some(RunEnd::Interrupted));
        assert_eq!(RunEnd::of("completed"), None);
        assert_eq!(RunEnd::of("closed by you"), None);
    }

    #[test]
    fn a_copied_turn_has_every_step_folded_ones_too_with_whole_commands_exit_codes_and_the_answer() {
        let mut items: Vec<(Item, usize, Option<usize>)> = vec![(call("in an earlier turn", State::Done), 0, None)];
        // Forty steps: a list shows eight and folds the rest; a copy has all of them.
        for n in 0..40 {
            items.push((call(&format!("step {n}"), State::Done), 1, None));
        }
        let heredoc = Item::Call {
            id: "h1".into(),
            tool: "Bash".into(),
            target: "cat > /tmp/notes.md <<'EOF'".into(),
            description: None,
            secs: Some(3),
            output: None,
            state: State::Failed,
            ask: None,
            tests: None,
            log: Some("Exit code 1\nNo such file or directory".into()),
            exit: None,
        };
        items.push((heredoc, 1, None));
        items.push((Item::Files { verb: FilesVerb::Edit, targets: vec!["src/a.rs".into(), "src/b.rs".into()], state: State::Done, changes: vec![] }, 1, None));
        let mut t = trace(items, None);
        t.commands.insert("h1".into(), "cat > /tmp/notes.md <<'EOF'\nline one\nline two\nEOF".into());
        let copied = turn_copy(&t, Some(1), "Got it, Reed.", "Wren · claude · Run 10 total · 10h 39m · done");
        assert_eq!(copied.count, 43, "40 commands, the heredoc and two files: the folded line's count");
        for n in 0..40 {
            assert!(copied.steps.contains(&format!("$ step {n}\n")), "step {n} is in the copy, folded or not");
        }
        assert!(!copied.steps.contains("in an earlier turn"), "only this turn's steps");
        assert!(copied.steps.contains("$ cat > /tmp/notes.md <<'EOF'\nline one\nline two\nEOF"), "the whole command, not its first line");
        assert!(copied.steps.contains("Ran · 1970-01-01T00:"), "each step says when");
        assert!(copied.steps.contains("· failed · exit 1 · 3s"), "{}", copied.steps);
        assert!(copied.steps.contains("No such file or directory"));
        assert!(copied.steps.contains("Edited") && copied.steps.contains("- src/b.rs"));
        assert!(copied.steps.starts_with("43 steps · 1 failed"));
        assert!(copied.steps.ends_with("Wren · claude · Run 10 total · 10h 39m · done"));
        assert!(!copied.steps.contains("Got it, Reed."), "Copy steps leaves the answer out");
        assert!(copied.all.contains("Answer:\nGot it, Reed.\n\nWren · claude"), "Copy all has the answer, then the status line");
        assert_eq!(copied.said("steps"), "Copied 43 steps");
        assert_eq!(copied.said("all"), "Copied 43 steps and the answer");
        assert_eq!(copied.said("answer"), "Copied the answer");
        assert_eq!(copy_status(&[Some("Wren".into()), None, Some("Run 7".into())]), "Wren · Run 7");
    }

    #[test]
    fn a_failure_opens_by_itself_and_done_work_folds() {
        assert!(opens(&call("cargo test", State::Failed)), "a failed command opens");
        assert!(!opens(&call("cargo build", State::Done)), "a done command folds");
        let mut tests = loomfox_core::test_output::Run { runner: loomfox_core::test_output::Runner::Cargo, failed: 1, passed: 213, suites: Vec::new(), trace: None };
        let with_tests = |tests: loomfox_core::test_output::Run| {
            let mut item = call("cargo test", State::Done);
            if let Item::Call { tests: slot, .. } = &mut item {
                *slot = Some(tests);
            }
            item
        };
        let failing = with_tests(tests.clone());
        assert!(opens(&failing), "a test run with a failed test opens, even when the command exited 0");
        tests.failed = 0;
        let passing = with_tests(tests);
        assert!(!opens(&passing), "all passed: folded");
    }

    #[test]
    fn a_folder_ask_is_a_card_then_a_row_by_you() {
        assert_eq!(
            access_shown("Mira", "Claude Code", "#contribution", None),
            AccessShown::Card {
                title: "Let Mira work in #contribution’s folder?".into(),
                line: "Claude Code asked to read and edit files there. This folder only, nothing above it.".into()
            }
        );
        assert_eq!(
            access_shown("Mira", "Claude Code", "#contribution", Some((true, "06:04".into()))),
            AccessShown::Row { words: "Allowed to work in #contribution’s folder".into(), dim: "by you · 06:04".into(), allowed: true }
        );
        assert!(matches!(access_shown("Mira", "Claude Code", "", Some((false, "06:04".into()))), AccessShown::Row { allowed: false, .. }));
    }

    #[test]
    fn an_edit_row_shows_the_lines_that_went_and_came() {
        let before = "Find 10 active open-source repos that welcome outside PRs.\na CONTRIBUTING file and a test suite.";
        let after = "Find 10 active Rust or TypeScript repos that welcome outside PRs.\na CONTRIBUTING file and a test suite.\nSkip repos that require a CLA.";
        let (lines, words) = edit_diff(before, after);
        let marks: String = lines.iter().map(|(mark, _)| *mark).collect();
        assert_eq!(marks, "-+ +");
        assert_eq!(words, "1 line changed, 1 added");
        assert_eq!(edit_diff("a", "a\nb").1, "1 line added");
        assert_eq!(edit_diff("a\nb", "a").1, "1 line removed");
        assert_eq!(edit_words(&["src/jsx/attribute.rs".into()], Some((6, 2)), false), ("Edited".into(), Some("src/jsx/attribute.rs".into()), Some("+6 −2".into())));
        assert_eq!(edit_words(&["a".into(), "b".into()], None, true).0, "Editing 2 files");
    }

    #[test]
    fn the_actions_row_offers_what_the_turn_can_do() {
        assert_eq!(actions(true, false, true, true), [Action::Copy, Action::Good, Action::Bad, Action::Retry]);
        assert_eq!(actions(true, false, false, true), [Action::Copy, Action::Good, Action::Bad], "Retry only on the latest turn");
        assert_eq!(actions(false, false, true, false), [Action::Good, Action::Bad], "nothing to copy, nothing to send again");
        assert!(actions(true, true, true, true).is_empty(), "a running turn shows its working row instead");
        assert_eq!(Action::Good.tip(), "Good response");
    }

    #[test]
    fn answered_and_elapsed_read_as_the_boards_write_them() {
        assert_eq!(answered_words(100, 322).as_deref(), Some("Answered in 3m 42s"));
        assert_eq!(answered_words(100, 100), None);
        assert_eq!(elapsed(6), "6s");
        assert_eq!(elapsed(72), "1m 12s");
        assert_eq!(elapsed(120), "2m");
        assert_eq!(elapsed(3900), "1h 5m");
        assert_eq!(thousands(1086), "1,086");
        assert_eq!(thousands(214), "214");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn chips_come_only_from_what_the_bots_said() {
        let unstarted = |id: &str| (id == "OPN-1").then(|| "theo".to_string());
        let untasked = |_: &str, _: &str| false;
        assert_eq!(suggestions(&[], &unstarted, &untasked), []);
        let answers = [("p2", "OPN-1 first, then OPN-2."), ("p3", "I can start OPN-1 now.")];
        assert_eq!(
            suggestions(&answers, &unstarted, &untasked),
            [Suggestion::Start { id: "OPN-1".into(), fox: "theo".into() }, Suggestion::MakeTask { post: "p3".into() }]
        );
        assert_eq!(suggestions(&[("p2", "Nothing to start.")], &unstarted, &untasked), [Suggestion::MakeTask { post: "p2".into() }]);
    }

    /// The newest answer already has its task: no "Make this a task" under it, and none moves
    /// up to an older answer.
    #[test]
    fn an_answer_with_its_task_offers_no_make_this_a_task() {
        let unstarted = |_: &str| None;
        let tasked = |post: &str, _: &str| post == "p3";
        assert_eq!(suggestions(&[("p2", "First look."), ("p3", "Done: OPN-6.")], &unstarted, &tasked), []);
        assert_eq!(suggestions(&[("p3", "Done: OPN-6."), ("p4", "One more thing.")], &unstarted, &tasked), [Suggestion::MakeTask { post: "p4".into() }]);
    }

    #[test]
    fn a_turns_own_commits_are_its_checkpoints() {
        let commit = |output: &str, state: State| {
            let mut item = call("git commit -m 'Add the failing test'", state);
            if let Item::Call { output: shown, .. } = &mut item {
                *shown = Some(output.into());
            }
            item
        };
        let items = [
            commit("[fix/7814 a3f9c21] Add the failing test\n 1 file changed", State::Done),
            commit("[fix/7814 b4e0d32] Not yet", State::Running),
            call("git status", State::Done),
            commit("nothing to commit, working tree clean", State::Done),
        ];
        assert_eq!(checkpoints(&items), [("a3f9c21".to_string(), "Add the failing test".to_string())]);
    }
}
