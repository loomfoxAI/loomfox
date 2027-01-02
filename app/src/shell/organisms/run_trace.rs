//! A bot's run as it shows in chat (the AI elements boards): its thinking, the commands it ran,
//! its plan, the files it read or changed, the pages it used, a command it asks you about, and
//! work it handed to another bot, under its name with how full its context is. Done work folds
//! into one line; running and failed work stays open; a click on a row's chevron opens or folds
//! it. Everything comes from the run's records ([`loomfox_core::run_trace`]); an agent that keeps
//! none Loomfox can read shows no trace.

use std::sync::{LazyLock, Mutex};

use gpui::{AnyElement, ClipboardItem, Context, FontWeight, SharedString, StyledText, div, prelude::*, px};

use loomfox_core::run_trace::{Ask, FilesVerb, Item, PlanState, State, Trace};

use crate::data::{CompanyView, DispatchView, Turn};
use crate::shell::organisms::ai::changes::{file_name, newest_edit};
use crate::shell::organisms::ai::model::{Copied, elapsed, files_words, turn_copy};
use crate::shell::organisms::ai::trace::{Words, kids, words};
use crate::shell::Shell;
use crate::shell::molecules::chat;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::organisms::selectable_text;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{
    BRAIN, CHECK, CHEVRON_DOWN, CHEVRON_RIGHT, CIRCLE, CIRCLE_CHECK, CIRCLE_X, COPY, EXTERNAL_LINK, FILE_CODE, FILE_TEXT, FLASK_CONICAL, GLOBE,
    LAYERS, ROUTE, SQUARE_TERMINAL, X, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Traces already read, re-read only when their files grow.
static TRACES: LazyLock<Mutex<loomfox_core::run_trace::Cache>> = LazyLock::new(Default::default);

/// A trace shows at most this many rows before "N earlier steps".
const SHOWN: usize = 8;

/// The rows a trace lists, in order with their indexes: turn `turn`'s (every turn's when None),
/// without a search's own row (its pages are the sources).
pub(in crate::shell) fn listed(trace: &Trace, turn: Option<usize>) -> Vec<(usize, &Item)> {
    trace
        .items
        .iter()
        .enumerate()
        .filter(|(ix, _)| turn.is_none_or(|turn| trace.meta.get(*ix).is_some_and(|meta| meta.turn == turn)))
        .filter(|(_, item)| !matches!(item, Item::Call { tool, .. } if tool == "WebSearch"))
        .collect()
}

/// The row standing for the rows folded away at the top, counted as the folded line counts
/// steps ([`model::steps`](crate::shell::organisms::ai::model::steps)), so the steps it hides
/// and the steps listed add up to that line's "Ran N steps": "41 earlier steps", "Earlier
/// thinking" when only thoughts are folded.
pub(in crate::shell) fn earlier<'a>(hidden: impl IntoIterator<Item = &'a Item>) -> String {
    match crate::shell::organisms::ai::model::steps(hidden) {
        0 => "Earlier thinking".to_string(),
        n => crate::shell::templates::companies::plural(n, "earlier step", "earlier steps"),
    }
}

/// Codex rollouts found by thread id, and when a lookup found none (looked for again after
/// [`LOOK_AGAIN`]: Codex writes the file once its first turn starts).
static ROLLOUTS: LazyLock<Mutex<std::collections::HashMap<String, Result<std::path::PathBuf, u64>>>> = LazyLock::new(Default::default);
const LOOK_AGAIN: u64 = 10;

/// Run `run`'s trace: a Claude Code session's transcripts, or a Codex session's rollout (found by
/// the thread id its notify reported, under `CODEX_HOME`). Empty without either.
pub(in crate::shell) fn trace_of(run: &DispatchView) -> Trace {
    let Some(session) = run.session.as_ref() else { return Trace::default() };
    // Steps without an end run while its program does, until its agent says its turn ended
    // (Stop, Codex's notify): an agent at its prompt after Stop runs nothing. Never from its
    // derived state alone, which a quiet hour of a long command, or a Codex turn its notify
    // hasn't ended yet, would call over.
    trace_of_session(session, run.live)
}

/// `trace` without its last call while that waits for your OK: its request says it wants to
/// run, so no row says it is running.
pub(in crate::shell) fn before_asked(mut trace: Trace) -> Trace {
    if matches!(trace.items.last(), Some(Item::Call { state: State::Running, .. })) {
        trace.items.pop();
        trace.meta.truncate(trace.items.len());
    }
    trace
}

/// Run `run`'s turn as chat shows it: [`DispatchView::turn`], else Working while its trace has a
/// step still running ([`Trace::running`]: its program runs and its turn hasn't ended). A Codex
/// turn begun by a message typed in says nothing until it ends, and a long command's hooks are
/// quiet; its transcript still tells that it works.
pub(in crate::shell) fn turn_of(run: &DispatchView) -> Turn {
    match run.turn() {
        turn @ (Turn::Working { .. } | Turn::Asking) => turn,
        turn if !run.live => turn,
        turn => {
            let trace = trace_of(run);
            if trace.running() { Turn::Working { since: trace.turns.last().copied().unwrap_or(run.started) } } else { turn }
        },
    }
}

/// [`trace_of`] for a session read from its file: `live` while its agent is mid-turn (its steps
/// without an end still run).
pub(crate) fn trace_of_session(session: &loomfox_core::usage::Session, live: bool) -> Trace {
    if session.agent == "codex" {
        let Some(rollout) = session.conversation.as_deref().and_then(codex_rollout) else { return Trace::default() };
        return TRACES.lock().map(|mut cache| cache.read(&[rollout], &session.file, live, true)).unwrap_or_default();
    }
    TRACES.lock().map(|mut cache| cache.read(&session.transcripts, &session.file, live, false)).unwrap_or_default()
}

/// A session's agent's final message of the turn that replied at `replied`
/// ([`loomfox_core::run_trace::final_said`]): from its Claude Code transcripts, or its Codex rollout.
pub(crate) fn final_said(session: &loomfox_core::usage::Session, replied: u64) -> Option<String> {
    let files: Vec<std::path::PathBuf> =
        if session.agent == "codex" { session.conversation.as_deref().and_then(codex_rollout).into_iter().collect() } else { session.transcripts.clone() };
    let mut text = String::new();
    for path in &files {
        if let Some(more) = loomfox_core::read_regular(path) {
            text.push_str(&more);
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    loomfox_core::run_trace::final_said(&text, replied)
}

/// The files run `run` changed in the turn it posted in at `at`, for a post of it that isn't its
/// newest: none unless the post is that turn's last (`later`: when the run posted after it). Reads
/// the trace already kept while its files are as they were.
pub(in crate::shell) fn changed_by(run: &DispatchView, at: u64, later: &[u64]) -> Vec<loomfox_core::run_diff::ChangedFile> {
    let Some(session) = run.session.as_ref() else { return Vec::new() };
    let codex = session.agent == "codex";
    let files = if codex { session.conversation.as_deref().and_then(codex_rollout).into_iter().collect() } else { session.transcripts.clone() };
    let window = |trace: &Trace, at: u64| crate::shell::organisms::ai::model::window_of(&trace.turns, at);
    TRACES
        .lock()
        .map(|mut cache| {
            let trace = cache.kept(&files, &session.file, run.live, codex);
            let turn = window(trace, at);
            if turn.is_none() || later.iter().any(|later| window(trace, *later) == turn) { Vec::new() } else { trace.changed(turn) }
        })
        .unwrap_or_default()
}

/// Codex's rollout for conversation `thread`, looked up at most every [`LOOK_AGAIN`] seconds
/// while there is none.
fn codex_rollout(thread: &str) -> Option<std::path::PathBuf> {
    // Tests never read your Codex folder.
    if cfg!(test) {
        return None;
    }
    let now = loomfox_core::time::now_secs();
    let mut known = ROLLOUTS.lock().ok()?;
    match known.get(thread) {
        Some(Ok(path)) if path.is_file() => return Some(path.clone()),
        Some(Err(at)) if now < at + LOOK_AGAIN => return None,
        _ => {},
    }
    let home = loomfox_core::platform::home().map(std::path::PathBuf::from)?;
    let found = loomfox_core::run_trace::codex_rollout(&loomfox_core::agents::codex_home(&home), thread);
    known.insert(thread.to_string(), found.clone().ok_or(now));
    found
}

/// "Working for 3m · step 3 of 4": how long its turn has gone (from the prompt that began it),
/// and its plan's step.
pub(in crate::shell) fn working_words(trace: &Trace, started: u64, now: u64) -> (String, Option<String>) {
    let words = format!("Working for {}", chat::short_elapsed(now.saturating_sub(started)));
    let step = trace.progress().and_then(|(_, total, on)| on.map(|on| format!("step {on} of {total}")));
    (words, step)
}

/// "Worked for 9s": a finished turn, as long as it went.
pub(in crate::shell) fn worked_words(secs: u64) -> String {
    format!("Worked for {}", chat::short_elapsed(secs))
}

/// How long, for a folded row: "18s", "1m 12s".
fn took(secs: Option<u64>) -> Option<String> {
    secs.filter(|secs| *secs > 0).map(elapsed)
}

/// What a call waiting for your OK names, and whether that is outside the project (`worktree`): a
/// path in it as it is there; anything else whole, never cut to a name that could pass for one
/// of its own files. Inside means the real path on disk is the typed one, under the project's real
/// folder: a symlink anywhere on the way, a `..`, or a path that can't be resolved is outside.
/// Shown with what doesn't print as itself escaped ([`crate::commands::shown`]).
fn asked_target(target: &str, worktree: Option<&std::path::Path>) -> (String, bool) {
    use std::path::{Component, Path, PathBuf};
    let Some(worktree) = worktree.filter(|_| !target.trim().is_empty()) else { return (target.to_string(), false) };
    let outside = || (target.to_string(), true);
    // macOS names one folder both /tmp and /private/tmp; elsewhere /private is a folder like any.
    let plain = |path: &Path| -> PathBuf {
        match path.strip_prefix("/private") {
            Ok(rest) if cfg!(target_os = "macos") => Path::new("/").join(rest),
            _ => path.to_path_buf(),
        }
    };
    // Cut short ("…", as the trace marks a name it cut) or more than one line: not the whole path.
    if target.starts_with('~') || target.ends_with('…') || target.contains(['\n', '\r']) {
        return outside();
    }
    let typed = worktree.join(target);
    let Ok(rel) = plain(&typed).strip_prefix(plain(worktree)).map(Path::to_path_buf) else { return outside() };
    if rel.components().any(|part| !matches!(part, Component::Normal(_) | Component::CurDir)) {
        return outside();
    }
    let rel: PathBuf = rel.components().filter(|part| matches!(part, Component::Normal(_))).collect();
    let Ok(home) = std::fs::canonicalize(worktree) else { return outside() };
    // Its deepest part that exists, resolved; what isn't there yet can't be a symlink.
    let parts: Vec<Component> = typed.components().collect();
    let Some(have) = (1..=parts.len()).rev().find(|n| std::fs::symlink_metadata(parts[..*n].iter().collect::<PathBuf>()).is_ok()) else { return outside() };
    let Ok(real) = std::fs::canonicalize(parts[..have].iter().collect::<PathBuf>()) else { return outside() };
    let real = parts[have..].iter().fold(real, |path, part| path.join(part));
    if real != home.join(&rel) {
        return outside();
    }
    if rel.as_os_str().is_empty() {
        // The project's folder itself.
        return (target.to_string(), false);
    }
    (rel.display().to_string(), false)
}

/// The byte ranges of a failed command's lines that say what went wrong (an error, a failed
/// test, a missing command), for red; every line when none says.
pub(in crate::shell) fn error_lines(text: &str) -> Vec<std::ops::Range<usize>> {
    const MARKS: [&str; 9] = ["error", "Error", "FAIL", "failed", "×", "✗", "not found", "panicked", "Expected"];
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let shown = line.trim_end_matches('\n');
        if MARKS.iter().any(|mark| shown.contains(mark)) {
            out.push(at..at + shown.len());
        }
        at += line.len();
    }
    if out.is_empty() && !text.is_empty() {
        out.push(0..text.len());
    }
    out
}

/// A plain-words reason for a failed command, when its output makes the cause obvious.
fn plain_reason(output: &str) -> Option<&'static str> {
    let output = output.to_lowercase();
    [
        ("no such file or directory", "A file or folder it named doesn't exist."),
        ("command not found", "That command isn't installed, or isn't on the PATH."),
        ("permission denied", "It isn't allowed to read or change that."),
        ("timed out", "It took too long and was stopped."),
    ]
    .into_iter()
    .find_map(|(mark, why)| output.contains(mark).then_some(why))
}

/// A text button that puts `text` on the clipboard and says Copied for a moment. `name` is
/// its element, its probe and its confirmation's key.
pub(in crate::shell) fn copy_button<V: 'static>(name: String, label: &'static str, text: String, theme: &Theme, cx: &mut Context<V>) -> AnyElement {
    let shown = crate::shell::atoms::changes::confirm_label(&name, label, "Copied", cx);
    let mark = name.clone();
    probed(
        name.clone(),
        div()
            .id(SharedString::from(name))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(12.0))
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(|this| this.text_color(theme.foreground))
            .child(icon(if shown == label { COPY } else { CIRCLE_CHECK }).size(px(13.0)).text_color(theme.muted_foreground))
            .child(shown)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                crate::shell::atoms::changes::mark(&mark);
                cx.notify();
            })),
    )
}

impl Shell {
    /// A code block from a post: its language and Copy over the code, in mono. Copy says
    /// Copied for a moment.
    pub(in crate::shell) fn code_block(&self, key: &str, lang: Option<&str>, code: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let copy = copy_button(format!("{key}-copy"), "Copy", code.to_string(), theme, cx);
        probed(
            key.to_string(),
            div()
                .mt_2()
                .max_w(px(620.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border)
                .bg(brand::panel())
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(10.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(12.0))
                        .text_color(theme.muted_foreground)
                        .child(div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(lang.unwrap_or("code").to_string()))
                        .child(div().ml_auto().child(copy))
                )
                // Lines stay whole and scroll sideways inside the box; they never widen it.
                .child(
                    div().id(SharedString::from(format!("{key}-code-scroll"))).overflow_x_scroll().flex().child(
                        div()
                            .flex_none()
                            .px(px(12.0))
                            .py(px(10.0))
                            .whitespace_nowrap()
                            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                            .text_size(px(12.0))
                            .line_height(px(19.5))
                            .text_color(theme.foreground.opacity(0.85))
                            .child(selectable_text::text(&self.ch.select, format!("{key}-code"), StyledText::new(SharedString::from(code.to_string())))),
                    ),
                )
                .into_any_element(),
        )
    }

    /// Whether trace row `key` is open: your click, else what its state says.
    fn trace_row_open(&self, key: &str, default: bool) -> bool {
        self.ch.trace_open.get(key).copied().unwrap_or(default)
    }

    /// One row: the chevron (when there is more under it), the state's mark, the words; a click
    /// on a row with more opens or folds it.
    #[allow(clippy::too_many_arguments)]
    fn trace_row(&self, key: &str, more: bool, open: bool, mark: AnyElement, state: State, words: Words, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let _ = theme;
        self.ai_line(key, more, open, mark, state, words, false, cx)
    }

    /// A test command's rows (Test Results): "Ran `cargo test` · 12 passed" folded, or "Ran 214
    /// tests, 1 failed" open with each file, a failing one open with its tests; under the failed
    /// test, the command and what it said in red (Stack Trace), then the frames in your code and
    /// the framework's folded.
    #[allow(clippy::too_many_arguments)]
    fn test_rows(
        &self,
        key: &str,
        command: &str,
        secs: Option<u64>,
        tests: &loomfox_core::test_output::Run,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let failed = tests.failed > 0;
        let trace = tests.trace.as_ref().filter(|_| failed);
        let more = !tests.suites.is_empty() || trace.is_some();
        let mut out = Vec::new();
        let row = if failed {
            let label = format!("Ran {}, {} failed", crate::shell::templates::companies::plural(tests.total(), "test", "tests"), tests.failed);
            let mark = icon(FLASK_CONICAL).size(px(14.0)).text_color(brand::failed()).into_any_element();
            self.trace_row(key, more, open, mark, State::Failed, words(label, None, None), theme, cx)
        } else {
            let passed = format!("{} passed", crate::shell::organisms::ai::model::thousands(tests.passed));
            let dim = match took(secs) {
                Some(took) => format!("{passed} · {took}"),
                None => passed,
            };
            self.trace_row(key, more, open, self.trace_mark(key, State::Done, SQUARE_TERMINAL, theme, cx), State::Done, words("Ran", Some(command.to_string()), Some(dim)), theme, cx)
        };
        out.push(row);
        if !open || !more {
            return out;
        }
        // The first failure's error and frames go under the first failing file; without files,
        // straight under the row.
        let mut trace_shown = false;
        let mut suites = Vec::new();
        for (ix, suite) in tests.suites.iter().enumerate() {
            let suite_key = format!("{key}-s{ix}");
            let bad = suite.failed > 0;
            let suite_open = self.trace_row_open(&suite_key, bad);
            let count = suite.count.max(suite.cases.len());
            let label = if bad {
                format!("{}, {}, {} failed", suite.name, crate::shell::templates::companies::plural(count, "test", "tests"), suite.failed)
            } else {
                format!("{}, {}", suite.name, crate::shell::templates::companies::plural(count, "test", "tests"))
            };
            let state = if bad { State::Failed } else { State::Done };
            let mark = icon(FILE_CODE).size(px(14.0)).text_color(if bad { brand::failed() } else { gpui::rgb(0xAAA9AD).into() }).into_any_element();
            let has = !suite.cases.is_empty() || (bad && trace.is_some() && !trace_shown);
            suites.push(self.ai_line(&suite_key, has, suite_open, mark, state, words(label, None, None), true, cx));
            if suite_open && has {
                let mut cases = Vec::new();
                for (n, case) in suite.cases.iter().enumerate() {
                    let case_key = format!("{suite_key}-c{n}");
                    let state = if case.passed { State::Done } else { State::Failed };
                    let mark = if case.passed {
                        icon(CHECK).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element()
                    } else {
                        icon(X).size(px(14.0)).text_color(brand::failed()).into_any_element()
                    };
                    let said = case.message.clone().filter(|_| !case.passed);
                    let case_open = self.trace_row_open(&case_key, said.is_some());
                    cases.push(self.ai_line(&case_key, said.is_some(), case_open, mark, state, words(case.name.clone(), None, None), true, cx));
                    if let Some(said) = said.filter(|_| case_open) {
                        cases.push(self.error_well(&case_key, command, &said));
                    }
                }
                if bad && !trace_shown && let Some(trace) = trace {
                    trace_shown = true;
                    if suite.cases.iter().all(|case| case.passed || case.message.is_none()) {
                        cases.push(self.error_well(&format!("{suite_key}-err"), command, &trace.error));
                    }
                    cases.extend(self.frame_rows(&format!("{key}-trace"), trace, cx));
                }
                suites.push(kids(cases));
            }
        }
        if let Some(trace) = trace.filter(|_| !trace_shown) {
            suites.push(self.error_well(&format!("{key}-err"), command, &trace.error));
            suites.extend(self.frame_rows(&format!("{key}-trace"), trace, cx));
        }
        out.push(kids(suites));
        out
    }

    /// What a failed test said, under the command that ran it: the command dim, the rest red.
    fn error_well(&self, key: &str, command: &str, said: &str) -> AnyElement {
        let head = format!("$ {command}\n\n");
        let text = format!("{head}{said}");
        let highlights = vec![
            (0..head.len(), gpui::HighlightStyle { color: Some(gpui::rgb(0x8E8D91).into()), ..Default::default() }),
            (head.len()..text.len(), gpui::HighlightStyle { color: Some(brand::failed()), ..Default::default() }),
        ];
        div()
            .w_full()
            .p(px(12.0))
            .rounded(px(14.0))
            .bg(crate::shell::organisms::ai::trace::well())
            .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
            .text_size(px(12.0))
            .line_height(px(19.5))
            .child(selectable_text::text(&self.ch.select, format!("{key}-err"), StyledText::new(SharedString::from(text)).with_highlights(highlights)))
            .into_any_element()
    }

    /// A stack trace's frames: yours as "function in file:line", then the framework's folded
    /// into one row.
    fn frame_rows(&self, key: &str, trace: &loomfox_core::test_output::Trace, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (framework, own): (Vec<_>, Vec<_>) = trace.frames.iter().partition(|frame| frame.framework);
        let frame_mark = || icon(FILE_TEXT).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element();
        let frame_words = |frame: &loomfox_core::test_output::Frame| match &frame.function {
            Some(function) => format!("{function} in {}", frame.location),
            None => frame.location.clone(),
        };
        let mut rows: Vec<AnyElement> = own
            .iter()
            .enumerate()
            .map(|(n, frame)| self.ai_line(&format!("{key}-f{n}"), false, false, frame_mark(), State::Done, words(frame_words(frame), None, None), true, cx))
            .collect();
        if !framework.is_empty() {
            let fw_key = format!("{key}-fw");
            let fw_open = self.trace_row_open(&fw_key, false);
            let mark = icon(LAYERS).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element();
            let label = crate::shell::templates::companies::plural(framework.len(), "framework frame", "framework frames");
            rows.push(self.ai_line(&fw_key, true, fw_open, mark, State::Done, words(label, None, None), true, cx));
            if fw_open {
                let frames = framework
                    .iter()
                    .enumerate()
                    .map(|(n, frame)| self.ai_line(&format!("{fw_key}-{n}"), false, false, frame_mark(), State::Done, words(frame_words(frame), None, None), true, cx))
                    .collect();
                rows.push(kids(frames));
            }
        }
        rows
    }

    /// The mark for a state: the spinner while it runs, else `still` in the row's colour.
    fn trace_mark(&self, key: &str, state: State, still: &'static [u8], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match state {
            State::Running => chat::spin(format!("{key}-spin"), theme, cx),
            State::Failed => icon(CIRCLE_X).size(px(14.0)).text_color(brand::failed()).into_any_element(),
            State::Done | State::Stopped => icon(still).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element(),
        }
    }

    /// What is under an open row, hung from the guide under its chevron.
    fn trace_nest(children: Vec<AnyElement>) -> AnyElement {
        kids(children)
    }

    /// One selectable line under a step: "No output", its exit code, why it failed.
    fn trace_note(&self, key: String, text: String, theme: &Theme, mono: bool) -> AnyElement {
        div()
            .max_w(px(620.0))
            .when(mono, |this| this.font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_color(theme.foreground.opacity(0.85)))
            .text_size(px(12.0))
            .line_height(px(19.5))
            .when(!mono, |this| this.text_color(theme.muted_foreground))
            .child(selectable_text::text(&self.ch.select, key, StyledText::new(SharedString::from(text))))
            .into_any_element()
    }

    /// A command's output, in mono, in its own well; red when it failed.
    fn trace_output(&self, key: &str, text: &str, failed: bool, theme: &Theme) -> AnyElement {
        let _ = theme;
        self.ai_output(key, text, failed)
    }

    /// Run `run`'s trace as rows, under its key `key` (unique on screen). None when it has
    /// nothing to show (an agent with no transcript Loomfox reads, or one that did nothing yet).
    pub(in crate::shell) fn trace_view(&self, company: &CompanyView, run: &DispatchView, trace: &Trace, key: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.trace_view_of(company, run, trace, None, None, key, theme, cx)
    }

    /// [`trace_view`](Self::trace_view) of turn `turn` only (every turn when None): what a
    /// folded line over one answer opens to, so its "Ran N steps" is what it lists.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn trace_view_of(
        &self,
        company: &CompanyView,
        run: &DispatchView,
        trace: &Trace,
        turn: Option<usize>,
        copied: Option<&Copied>,
        key: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let worktree = run.session.as_ref().and_then(|session| session.worktree.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        let items = listed(trace, turn);
        let all_key = format!("{key}-all");
        let hidden = if self.trace_row_open(&all_key, false) { 0 } else { items.len().saturating_sub(SHOWN) };
        if hidden > 0 {
            let words = words(earlier(items[..hidden].iter().map(|(_, item)| *item)), None, None);
            let mark = icon(LAYERS).size(px(14.0)).text_color(theme.muted_foreground).into_any_element();
            rows.push(self.trace_row(&all_key, true, false, mark, State::Done, words, theme, cx));
        }
        // While it works, what it changed last shows its lines.
        let working = run.live && turn.is_none_or(|turn| turn + 1 == trace.turns.len()) && matches!(turn_of(run), Turn::Working { .. } | Turn::Asking);
        let newest = working.then(|| newest_edit(trace, turn)).flatten();
        for (ix, item) in items.into_iter().skip(hidden) {
            let row_key = format!("{key}-{ix}");
            rows.extend(self.trace_item(company, run, item, newest == Some(ix), &row_key, worktree.as_deref(), theme, cx));
        }
        // Of one turn, only what it handed out: a session that lives for hours has many.
        let from = turn.and_then(|turn| trace.turns.get(turn)).copied().unwrap_or(run.started);
        let until = turn.and_then(|turn| trace.turns.get(turn + 1)).copied().or(run.ended).unwrap_or(u64::MAX);
        rows.extend(self.handed_out(company, run, (from, until), key, theme, cx));
        // Every step listed here, folded ones too, with whole commands and outputs (and the
        // answer and status line when given), always there so a failure can be copied.
        if !rows.is_empty() {
            let copied = copied.cloned().unwrap_or_else(|| turn_copy(trace, turn, "", ""));
            rows.push(div().pl(px(24.0)).py_1().child(self.copy_log(format!("{key}-copylog"), copied, theme, cx)).into_any_element());
        }
        (!rows.is_empty()).then(|| div().mt_1().max_w(px(640.0)).flex().flex_col().children(rows).into_any_element())
    }

    /// One item's rows. `newest`: it is what the bot changed last, and it still works.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn trace_item(
        &self,
        company: &CompanyView,
        run: &DispatchView,
        item: &Item,
        newest: bool,
        key: &str,
        worktree: Option<&std::path::Path>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = self.trace_row_open(key, crate::shell::organisms::ai::model::opens(item));
        let more = item.has_more();
        let mut out = Vec::new();
        match item {
            Item::Thinking { secs, text, state } => {
                let (label, mark) = match state {
                    State::Running => ("Thinking…".to_string(), chat::spin(format!("{key}-spin"), theme, cx)),
                    _ => (
                        match took(*secs) {
                            Some(secs) => format!("Thought for {secs}"),
                            None => "Thought".to_string(),
                        },
                        icon(BRAIN).size(px(14.0)).text_color(gpui::rgb(0xAAA9AD)).into_any_element(),
                    ),
                };
                out.push(self.trace_row(key, more, open, mark, *state, words(label, None, None), theme, cx));
                if open && more {
                    out.push(Self::trace_nest(vec![
                        div()
                            .max_w(px(560.0))
                            .text_size(px(13.5))
                            .line_height(px(20.0))
                            .text_color(crate::shell::organisms::ai::trace::dim())
                            .child(selectable_text::text(&self.ch.select, format!("{key}-text"), StyledText::new(SharedString::from(text.clone()))))
                            .into_any_element(),
                    ]));
                }
            },
            Item::Call { tool, target, secs, output, state, ask, tests, exit, .. } => {
                let command = tool == "Bash";
                // A test command whose output a runner wrote: its tests, not its output.
                if let Some(tests) = tests.as_ref().filter(|_| matches!(state, State::Done | State::Failed) && *ask != Some(Ask::Denied)) {
                    out.extend(self.test_rows(key, target, *secs, tests, open, theme, cx));
                    return out;
                }
                let shown = if command { target.trim().to_string() } else { format!("{tool} {}", file_name(target, worktree)).trim_end().to_string() };
                if *ask == Some(Ask::Waiting) && *state == State::Running {
                    let (asked, outside) = if command { (shown.clone(), false) } else { asked_target(target, worktree) };
                    let asked = if command { asked } else { format!("{tool} {asked}").trim_end().to_string() };
                    out.push(self.confirmation(company, run, if command { "Run" } else { "Allow" }, &crate::commands::shown(&format!("{asked}?")), outside, key, theme, cx));
                    return out;
                }
                let refused = crate::shell::organisms::ai::model::refused(*state, *ask);
                let (label, shown, dim) = match refused {
                    Some(_) => ("Asked to run".to_string(), Some(shown.clone()), Some(t!("turn.refused_by_loomfox").into_owned())),
                    None => crate::shell::organisms::ai::model::call_words(tool, &shown, *state, *ask, took(*secs)),
                };
                // Why, under it, from the start.
                if refused.is_some() {
                    let mark = icon(CIRCLE_X).size(px(14.0)).text_color(theme.muted_foreground).into_any_element();
                    out.push(self.trace_row(key, false, false, mark, State::Done, words(label, shown, dim), theme, cx));
                    out.push(Self::trace_nest(vec![probed(format!("{key}-refused"), self.trace_note(format!("{key}-why"), t!("turn.refused_too_long").into_owned(), theme, false))]));
                    return out;
                }
                let mark_icon = if *state == State::Failed { CIRCLE_X } else { SQUARE_TERMINAL };
                let mark = match (state, ask) {
                    (_, Some(Ask::Denied | Ask::Unanswered | Ask::Refused)) => icon(CIRCLE_X).size(px(14.0)).text_color(theme.muted_foreground).into_any_element(),
                    _ => self.trace_mark(key, *state, mark_icon, theme, cx),
                };
                let unrun = matches!(ask, Some(Ask::Denied | Ask::Unanswered | Ask::Refused));
                let more = more && !unrun;
                out.push(self.trace_row(key, more, open, mark, if unrun { State::Done } else { *state }, words(label, shown, dim), theme, cx));
                if open && more {
                    let failed = *state == State::Failed;
                    let mut nest = Vec::new();
                    // The row cuts a long command short; a failed one is here whole, wrapped.
                    if command && failed {
                        nest.push(self.trace_note(format!("{key}-cmd"), format!("$ {target}"), theme, true));
                    }
                    match output {
                        Some(output) => nest.push(self.trace_output(key, output, failed, theme)),
                        None => nest.push(self.trace_note(format!("{key}-none"), "No output".to_string(), theme, false)),
                    }
                    if failed {
                        // Claude Code's result already says its exit code; Codex's doesn't.
                        if let Some(code) = exit.filter(|_| !output.as_deref().is_some_and(|text| text.starts_with("Exit code"))) {
                            nest.push(self.trace_note(format!("{key}-exit"), format!("Exit code {code}"), theme, false));
                        }
                        if let Some(why) = output.as_deref().and_then(plain_reason) {
                            nest.push(self.trace_note(format!("{key}-why"), why.to_string(), theme, false));
                        }
                    }
                    if failed {
                        nest.push(copy_button(format!("{key}-copy"), "Copy", item.log(), theme, cx));
                    }
                    out.push(Self::trace_nest(nest));
                }
            },
            Item::Files { verb: FilesVerb::Edit, .. } => out.extend(self.edit_rows(item, key, worktree, newest, theme, cx)),
            Item::Files { verb, targets, state, .. } => {
                let shown: Vec<String> = targets.iter().map(|target| file_name(target, worktree)).collect();
                let (bold, mono, dim) = files_words(*verb, &shown, None, *state == State::Running);
                // One file is the row itself; more list under it.
                let more = more && shown.len() > 1;
                let mark = self.trace_mark(key, *state, FILE_TEXT, theme, cx);
                out.push(self.trace_row(key, more, open, mark, *state, words(bold, mono, dim), theme, cx));
                if open && more {
                    let rows = targets
                        .iter()
                        .enumerate()
                        .map(|(k, target)| {
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .py(px(1.0))
                                .font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric())
                                .text_size(px(12.0))
                                .text_color(theme.foreground.opacity(0.85))
                                .child(icon(FILE_TEXT).size(px(13.0)).text_color(theme.muted_foreground))
                                .child(div().min_w_0().truncate().child(selectable_text::text(
                                    &self.ch.select,
                                    format!("{key}-f{k}"),
                                    StyledText::new(SharedString::from(file_name(target, worktree))),
                                )))
                                .into_any_element()
                        })
                        .collect();
                    out.push(Self::trace_nest(rows));
                }
            },
            Item::Plan { steps } => {
                let done = steps.iter().filter(|step| step.state == PlanState::Completed).count();
                let title = run
                    .task
                    .as_deref()
                    .and_then(|key| company.task_rows().find(|row| row.task.as_ref().is_some_and(|task| task.key == key) && company.projects.get(row.project).is_some_and(|project| project.id == run.project)))
                    .and_then(|row| row.task.as_ref().map(|task| task.title.clone()))
                    .filter(|title| !title.trim().is_empty());
                let label = match title {
                    Some(title) => format!("Plan: {title}"),
                    None => "Plan".to_string(),
                };
                let mark = icon(ROUTE).size(px(14.0)).text_color(theme.muted_foreground).into_any_element();
                out.push(self.trace_row(key, more, open, mark, State::Done, words(label, None, Some(format!("{done} of {} done", steps.len()))), theme, cx));
                if open {
                    let live = matches!(turn_of(run), Turn::Working { .. });
                    let rows = steps
                        .iter()
                        .enumerate()
                        .map(|(k, step)| {
                            let step_key = format!("{key}-s{k}");
                            // Present tense while it runs, as written when it is done or to do.
                            let (state, text, mark) = match step.state {
                                PlanState::InProgress if live => (
                                    State::Running,
                                    step.active.clone().unwrap_or_else(|| step.text.clone()),
                                    chat::spin(format!("{step_key}-spin"), theme, cx),
                                ),
                                PlanState::Completed => (State::Done, step.text.clone(), icon(CIRCLE_CHECK).size(px(14.0)).text_color(theme.muted_foreground).into_any_element()),
                                _ => (State::Done, step.text.clone(), icon(CIRCLE).size(px(14.0)).text_color(theme.muted_foreground.opacity(0.6)).into_any_element()),
                            };
                            self.trace_row(&step_key, false, false, mark, state, words(text, None, None), theme, cx)
                        })
                        .collect();
                    out.push(Self::trace_nest(rows));
                }
            },
            Item::Sources { sources } => {
                if sources.is_empty() {
                    return out;
                }
                let mark = icon(GLOBE).size(px(14.0)).text_color(theme.muted_foreground).into_any_element();
                let label = format!("Used {}", crate::shell::templates::companies::plural(sources.len(), "source", "sources"));
                out.push(self.trace_row(key, more, open, mark, State::Done, words(label, None, None), theme, cx));
                if open {
                    let rows = sources
                        .iter()
                        .enumerate()
                        .map(|(k, source)| {
                            let url = source.url.clone();
                            let title = match &source.title {
                                Some(title) => format!("{title} · {}", source.host()),
                                None => source.host(),
                            };
                            let source_key = format!("{key}-u{k}");
                            div()
                                .id(SharedString::from(source_key.clone()))
                                .flex()
                                .items_center()
                                .gap_2()
                                .py(px(3.0))
                                .text_size(px(13.0))
                                .cursor_pointer()
                                .child(icon(GLOBE).size(px(14.0)).text_color(theme.muted_foreground))
                                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(selectable_text::text(
                                    &self.ch.select,
                                    source_key.clone(),
                                    StyledText::new(SharedString::from(title)),
                                )))
                                .child(icon(EXTERNAL_LINK).size(px(12.0)).text_color(theme.muted_foreground))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.open_url(&url);
                                }))
                                .into_any_element()
                        })
                        .collect();
                    out.push(Self::trace_nest(rows));
                }
            },
        }
        out
    }

    /// A command the run waits for you to allow: "Run rm -rf dist?" and where. Its agent asks
    /// in its own session, and Loomfox never answers for you: Answer opens where you answer it
    /// (as Needs you does), which lists it too.
    #[allow(clippy::too_many_arguments)]
    /// `outside`: what it names is outside the project, which is said under it.
    fn confirmation(&self, company: &CompanyView, run: &DispatchView, verb: &'static str, what: &str, outside: bool, key: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let who = run.worker.as_deref().and_then(|id| company.profile(id)).map(|fox| fox.name.clone()).unwrap_or_default();
        let place = company.projects.iter().find(|project| project.id == run.project).map(|project| project.name.clone()).unwrap_or_else(|| run.project.clone());
        // Answered in its own terminal, opened over the chat. Without it (this app doesn't show
        // that session), a run with a row in Code is answered there; a direct message's or a
        // channel folder's has none, and that is said, with no button that would lead nowhere.
        let terminal = run.session.as_ref().and_then(|session| self.run_terminal(&session.file, cx));
        let hidden = run.project.is_empty();
        let line = match (hidden, who.is_empty()) {
            (true, _) if terminal.is_some() => t!("turn.asks_terminal").into_owned(),
            (true, _) => t!("turn.asks_hidden").into_owned(),
            (false, true) => format!("in {place}"),
            (false, false) => format!("{who} · in {place}"),
        };
        let waiting = run.session.as_ref().filter(|_| !hidden).and_then(|session| company.home.runs.iter().find(|view| view.file == session.file)).cloned();
        // A question is read whole; a command is one line, as its row was.
        let question = verb.is_empty();
        // Its agent waits on an MCP sign-in: Sign in types its sign-in command (`/mcp`) into this
        // run's own session and opens its terminal, where you pick the server.
        let sign_in = run
            .session
            .as_ref()
            .filter(|_| question)
            .and_then(|session| {
                let caps = self.agents.spec(&session.agent)?.caps;
                let (label, command) = crate::shell::organisms::workflow_chat::sign_in_for(caps, &company.path, run.worker.as_deref(), what)?;
                Some((label, command, session.file.clone()))
            })
            .map(|(label, command, file)| {
                let name = if who.is_empty() { t!("turn.its_terminal").into_owned() } else { who.clone() };
                probed(
                    format!("{key}-sign-in"),
                    Button::new(SharedString::from(format!("{key}-sign-in")), label).size(ButtonSize::Sm).rounded_full().on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.session_sign_in(file.clone(), command.clone(), name.clone(), window, cx);
                    })),
                )
            });
        let answer = (terminal.is_some() || waiting.is_some()).then(|| {
            probed(
                format!("{key}-answer"),
                Button::new(SharedString::from(format!("{key}-answer")), t!("needs.answer").into_owned())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(terminal) = &terminal {
                            this.co.run_terminal = Some(terminal.clone());
                            // The dialog focuses it when first drawn; typed keys may come sooner.
                            window.focus(&gpui::Focusable::focus_handle(terminal, cx), cx);
                            cx.notify();
                        } else if let Some(view) = &waiting {
                            this.need_action(crate::shell::templates::companies::NeedAction::Answer(view.clone()), window, cx);
                        }
                    })),
            )
        });
        probed(
            format!("{key}-confirm"),
            chat::card(chat::CardTone::Attention, theme)
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .flex_none()
                        .size(px(32.0))
                        .rounded(px(9.0))
                        .bg(brand::fox_orange().opacity(0.16))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(SQUARE_TERMINAL).size(px(16.0)).text_color(brand::fox_orange())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_1()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .children((!question).then(|| div().flex_none().child(verb)))
                                // Outside the project the whole path is the point: wrapped, never cut.
                                .child(div().debug_selector({
                                    let key = key.to_string();
                                    move || format!("{key}-what")
                                }).min_w_0().when(!question && !outside, |this| this.truncate()).font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).text_size(px(13.0)).child(selectable_text::text(
                                    &self.ch.select,
                                    format!("{key}-what"),
                                    StyledText::new(SharedString::from(what.to_string())),
                                ))),
                        )
                        .children(outside.then(|| probed(format!("{key}-outside"), div().mt_0p5().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(brand::fox_orange()).child(t!("turn.outside_project").into_owned()))))
                        .child(div().mt_0p5().text_xs().text_color(theme.muted_foreground).child(line))
                        .when(answer.is_some() || sign_in.is_some(), |this| this.child(div().mt(px(10.0)).flex().gap_2().children(sign_in).children(answer))),
                )
                .child(div().flex_none().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(brand::fox_orange()).child("Needs you")),
        )
    }

    /// What `run`'s agent asks you when nothing else shown says it: a question of its own, or a
    /// prompt its records don't tie to a step. None while it asks nothing, waits on a command
    /// request (its own card), or `trace` already shows the prompt.
    pub(in crate::shell) fn question_card(&self, company: &CompanyView, run: &DispatchView, trace: &Trace, key: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(loomfox_core::task_state::TaskState::NeedsYou { question, .. }) = run.state.as_ref().filter(|_| turn_of(run) == Turn::Asking) else { return None };
        // Waiting on its request: that request says it, and once you answered it the agent reads
        // your answer within the second. (A request that couldn't be filed says "Allow …?".)
        if loomfox_core::approval::command::is_waiting_detail(question) || trace.waiting().is_some() {
            return None;
        }
        let asked = crate::shell::organisms::markdown::plain_line(question);
        let asked = if asked.is_empty() { t!("turn.asks_you").into_owned() } else { asked };
        Some(self.confirmation(company, run, "", &asked, false, key, theme, cx))
    }

    /// The command request in Needs you `run`'s agent waits on.
    pub(in crate::shell) fn asked_command<'a>(&self, company: &'a CompanyView, run: &DispatchView, now: u64) -> Option<&'a loomfox_core::approval::Approval> {
        loomfox_core::approval::command::waiting_for(&company.home.approvals, run.worker.as_deref()?, &run.session.as_ref()?.file, now)
    }

    /// Work `run`'s bot handed to other bots while it ran: "Fern is working on it · ALX-14 ·
    /// from Wren" with Fern's latest steps under it, then "Fern finished ALX-14 · 3 commands ·
    /// 2m", which opens the task.
    #[allow(clippy::too_many_arguments)]
    fn handed_out(&self, company: &CompanyView, run: &DispatchView, (from_at, until): (u64, u64), key: &str, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(by) = run.worker.as_deref() else { return Vec::new() };
        let from = company.fox_name(by);
        let now = loomfox_core::time::now_secs();
        company
            .home
            .dispatches
            .iter()
            .filter(|other| other.n != run.n && other.by.as_deref() == Some(by) && other.started >= from_at && other.started <= until)
            .map(|other| {
                let sub_key = format!("{key}-h{}", other.n);
                let worker = other.worker.clone().unwrap_or_default();
                let fox = company.profile(&worker);
                let name = fox.map(|fox| fox.name.clone()).unwrap_or_else(|| worker.clone());
                let face = fox_avatar(&name, fox.and_then(|fox| fox.portrait.as_ref()), 18.0);
                let row = other.task.as_deref().and_then(|task_key| {
                    company
                        .task_rows()
                        .find(|row| row.task.as_ref().is_some_and(|task| task.key == task_key) && company.projects.get(row.project).is_some_and(|project| project.id == other.project))
                });
                let id = row.and_then(|row| row.task.as_ref().and_then(|task| task.id.clone())).or_else(|| other.task.clone()).unwrap_or_default();
                let trace = trace_of(other);
                // Working only mid-turn: at its prompt after its turn it has finished.
                let turn = turn_of(other);
                let working = matches!(turn, Turn::Working { .. } | Turn::Asking);
                let (label, dim, state) = if working {
                    (format!("{name} is working on it"), format!("{id} · from {from}"), State::Running)
                } else {
                    let secs = match turn {
                        Turn::Worked { secs } if other.live => secs,
                        _ => other.ended.unwrap_or(now).saturating_sub(other.started),
                    };
                    let ran = crate::shell::templates::companies::plural(trace.commands(), "command", "commands");
                    (format!("{name} finished {id}"), format!("{ran} · {}", chat::short_elapsed(secs)), State::Done)
                };
                let open = self.trace_row_open(&sub_key, working);
                let more = !trace.is_empty();
                let mark = match state {
                    State::Running => chat::spin(format!("{sub_key}-spin"), theme, cx),
                    _ => icon(CIRCLE_CHECK).size(px(14.0)).text_color(theme.muted_foreground).into_any_element(),
                };
                let header = div()
                    .id(SharedString::from(sub_key.clone()))
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py(px(3.0))
                    .text_size(px(13.0))
                    .text_color(theme.muted_foreground)
                    .child(div().flex_none().w(px(16.0)).flex().justify_center().children(
                        more.then(|| icon(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }).size(px(12.0)).text_color(theme.muted_foreground)),
                    ))
                    .child(div().flex_none().w(px(16.0)).flex().justify_center().child(mark))
                    .child(face)
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if state == State::Running { crate::shell::organisms::ai::trace::live_text() } else { theme.foreground })
                            .child(selectable_text::text(&self.ch.select, format!("{sub_key}-l"), StyledText::new(SharedString::from(label)))),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(selectable_text::text(&self.ch.select, format!("{sub_key}-d"), StyledText::new(SharedString::from(dim)))))
                    .when(!working && row.is_some(), |this| this.child(icon(EXTERNAL_LINK).size(px(12.0)).text_color(theme.muted_foreground)))
                    .cursor_pointer()
                    .on_click({
                        let (toggle, project, task) = (sub_key.clone(), other.project.clone(), other.task.clone());
                        let done = !working;
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            // A finished one opens its task (in Companies); a live one opens or
                            // folds its steps.
                            if done && let Some(task) = &task {
                                this.open_task_page(&project, task, window, cx);
                                return;
                            }
                            let now = !this.trace_row_open(&toggle, open);
                            this.ch.trace_open.insert(toggle.clone(), now);
                            cx.notify();
                        })
                    });
                let mut card = chat::card(chat::CardTone::Plain, theme).py(px(6.0)).child(probed(sub_key.clone(), header));
                if open && more {
                    // Its latest steps, as its own trace shows them.
                    let worktree = other.session.as_ref().and_then(|session| session.worktree.clone());
                    let steps: Vec<AnyElement> = trace
                        .items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| matches!(item, Item::Call { .. } | Item::Files { .. }))
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .take(3)
                        .rev()
                        .flat_map(|(ix, item)| {
                            self.trace_item(company, other, item, false, &format!("{sub_key}-{ix}"), worktree.as_deref(), theme, cx)
                        })
                        .collect();
                    card = card.child(Self::trace_nest(steps));
                }
                card.into_any_element()
            })
            .collect()
    }

    /// "11% context" next to a bot's name; hovering shows the tokens. None for a model whose
    /// window Loomfox doesn't know.
    pub(in crate::shell) fn context_pill(&self, trace: &Trace, key: &str, theme: &Theme) -> Option<AnyElement> {
        let context = trace.context.as_ref()?;
        let percent = context.percent()?;
        let window = context.window?;
        let thousands = |n: u64| if n >= 1000 { format!("{:.1}k", n as f64 / 1000.0) } else { n.to_string() };
        let tip = format!(
            "{} / {} tokens · input {} · cached {} · output {}",
            thousands(context.used()),
            thousands(window),
            thousands(context.input),
            thousands(context.cached),
            thousands(context.output)
        );
        Some(probed(
            format!("{key}-context"),
            crate::ui::tooltip::Tooltip::new(SharedString::from(format!("{key}-context-tip")), tip).trigger(div()
                .flex_none()
                .px(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .font_features(crate::tokens::fonts::numeric())
                .text_color(theme.muted_foreground)
                .child(format!("{percent}% context"))),
        ))
    }

    /// Under a live run's trace, its turn as its session tells it ([`DispatchView::turn`]):
    /// "Working for 3m · step 3 of 4" with Stop mid-turn, "Worked for 9s" once its turn ended
    /// (its agent at its prompt), and nothing while it asks (the trace's question says it) or
    /// once its run is over (its summary says how it went).
    pub(in crate::shell) fn turn_card(&self, trace: &Trace, run: &DispatchView, key: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        match turn_of(run) {
            Turn::Working { since } => Some(self.working_card(trace, run, since, key, theme, cx)),
            Turn::Worked { secs } if run.live => Some(probed(
                format!("{key}-worked"),
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(13.0))
                    .text_color(theme.muted_foreground)
                    .font_features(crate::tokens::fonts::numeric())
                    .child(icon(CIRCLE_CHECK).size(px(14.0)).text_color(theme.muted_foreground))
                    .child(worked_words(secs)),
            )),
            _ => None,
        }
    }

    /// "Working for 3m · step 3 of 4" with Stop, timed from `since` (its turn's start).
    fn working_card(&self, trace: &Trace, run: &DispatchView, since: u64, key: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let stop = run.session.as_ref().and_then(|session| self.current_company()?.home.runs.iter().find(|view| view.file == session.file).cloned());
        let stop = stop.map(|stop| {
            self.co.esc_stops.borrow_mut().push(stop.file.clone());
            crate::shell::molecules::chat::stop_with_esc(probed(
                format!("{key}-stop"),
                Button::new(SharedString::from(format!("{key}-stop")), "Stop")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_run(stop.clone(), cx);
                        cx.notify();
                    })),
            ))
            .into_any_element()
        });
        self.working_line(trace, since, stop, key, theme, cx)
    }

    /// The card of [`working_card`](Self::working_card) with `stop` at its end.
    pub(in crate::shell) fn working_line(&self, trace: &Trace, since: u64, stop: Option<AnyElement>, key: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (words, step) = working_words(trace, since, loomfox_core::time::now_secs());
        chat::card(chat::CardTone::Live, theme)
            .flex()
            .items_center()
            .gap_3()
            .child(chat::spin(format!("{key}-working"), theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_1()
                    .text_sm()
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(words))
                    .children(step.map(|step| div().min_w_0().truncate().text_color(theme.muted_foreground).font_features(crate::tokens::fonts::numeric()).child(format!("· {step}")))),
            )
            .children(stop)
            .into_any_element()
    }

    /// "Copy log": everything in `copied` (its steps, and the answer and status line when it has
    /// them), saying what it copied ("Copied 31 steps").
    pub(in crate::shell) fn copy_log(&self, name: String, copied: Copied, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let shown = crate::shell::atoms::changes::confirm_label(&name, "Copy log", "Copied", cx);
        let mark = name.clone();
        probed(
            name.clone(),
            div()
                .id(SharedString::from(name))
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(12.0))
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|this| this.text_color(theme.foreground))
                .child(icon(if shown == "Copied" { CIRCLE_CHECK } else { COPY }).size(px(13.0)).text_color(theme.muted_foreground))
                .child(shown)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.all.clone()));
                    crate::shell::atoms::changes::mark(&mark);
                    this.flash(copied.said(if copied.all == copied.steps { "steps" } else { "all" }), cx);
                })),
        )
    }

    /// Copy under a bot's answer that has a run: a menu of Copy answer (its text), Copy steps
    /// (every step of its turn, see [`turn_copy`]) and Copy all (both, with the status line),
    /// each saying what it copied.
    pub(in crate::shell) fn post_copy_menu(&self, key: &str, answer: &str, copied: Copied, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
        use crate::ui::popover::{Align, Side};
        let name = format!("{key}-copy");
        let open = self.ch.copy_menu.as_deref() == Some(name.as_str());
        let done = crate::shell::atoms::changes::confirm_label(&name, "Copy", "Copied", cx) == "Copied";
        let trigger = div()
            .id(SharedString::from(name.clone()))
            .flex_none()
            .h(px(28.0))
            .px(px(7.0))
            .gap(px(2.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|this| this.bg(theme.accent))
            .child(icon(if done { CIRCLE_CHECK } else { COPY }).size(px(14.0)).text_color(theme.muted_foreground))
            .child(icon(crate::tokens::icons::CHEVRON_DOWN).size(px(12.0)).text_color(theme.muted_foreground));
        let pick = |what: &'static str, text: String, name: String, copied: Copied| {
            MenuItem::new(match what {
                "answer" => "Copy answer",
                "steps" => "Copy steps",
                _ => "Copy all",
            })
            .on_select(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                crate::shell::atoms::changes::mark(&name);
                this.ch.copy_menu = None;
                this.flash(copied.said(what), cx);
            }))
        };
        let toggle = name.clone();
        let menu = DropdownMenu::new(SharedString::from(format!("{name}-menu")), open)
            .side(Side::Bottom)
            .align(Align::Start)
            .width(px(180.0))
            .trigger(probed(name.clone(), trigger))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.ch.copy_menu = open.then(|| toggle.clone());
                cx.notify();
            }))
            .item(pick("answer", answer.to_string(), name.clone(), copied.clone()))
            .item(pick("steps", copied.steps.clone(), name.clone(), copied.clone()))
            .item(pick("all", copied.all.clone(), name.clone(), copied));
        // Its click opens the menu and goes no further (the post under it opens its thread).
        div().id(SharedString::from(format!("{name}-wrap"))).flex_none().on_click(|_, _, cx| cx.stop_propagation()).child(menu).into_any_element()
    }

    /// Copy under a bot's post on hover: its text (not its run's log: Copy log has that) to the
    /// clipboard, the icon a check for a moment.
    pub(in crate::shell) fn post_copy(&self, key: &str, text: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = text.to_string();
        let name = format!("{key}-copy");
        let done = crate::shell::atoms::changes::confirm_label(&name, "Copy", "Copied", cx) == "Copied";
        probed(
            name.clone(),
            crate::ui::tooltip::Tooltip::new(SharedString::from(format!("{key}-copy-tip")), "Copy message").trigger(div()
                .id(SharedString::from(format!("{key}-copy")))
                .flex_none()
                .size(px(28.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|this| this.bg(theme.accent))
                .child(icon(if done { CIRCLE_CHECK } else { COPY }).size(px(14.0)).text_color(theme.muted_foreground))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    crate::shell::atoms::changes::mark(&name);
                    cx.notify();
                }))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, point};

    /// A window holding one Copy button over `text`.
    struct Copying(&'static str);

    impl Render for Copying {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(copy_button("test-copy".to_string(), "Copy log", self.0.to_string(), &Theme::dark(), cx))
        }
    }

    #[gpui::test]
    fn clicking_copy_log_puts_the_log_on_the_clipboard(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Copying("$ cat missing.json\nExit code 1\ncat: missing.json: No such file or directory"));
        cx.write_to_clipboard(ClipboardItem::new_string("before".to_string()));
        cx.run_until_parked();
        cx.simulate_click(point(gpui::px(300.0), gpui::px(300.0)), gpui::Modifiers::default());
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("before"), "a click beside the button copies nothing");
        cx.simulate_click(point(gpui::px(12.0), gpui::px(8.0)), gpui::Modifiers::default());
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("$ cat missing.json\nExit code 1\ncat: missing.json: No such file or directory"));
    }

    /// What a call waiting for you names: inside the project, the path in it; anywhere else, the
    /// whole path, marked as outside.
    #[test]
    #[cfg(unix)]
    fn a_target_outside_the_project_is_asked_about_in_full() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let shop = root.join("wt/shop");
        let away = root.join("away");
        std::fs::create_dir_all(shop.join("src")).unwrap();
        std::fs::create_dir_all(&away).unwrap();
        std::fs::create_dir_all(root.join("wt/shop-other")).unwrap();
        let at = |path: &std::path::Path| path.display().to_string();
        let project = Some(shop.as_path());
        assert_eq!(asked_target(&at(&shop.join("src/app.rs")), project), ("src/app.rs".to_string(), false));
        assert_eq!(asked_target("src/app.rs", project), ("src/app.rs".to_string(), false));
        assert_eq!(asked_target("src/new/deep.rs", project), ("src/new/deep.rs".to_string(), false), "not there yet");
        assert_eq!(asked_target(&at(&shop), project), (at(&shop), false));
        // A symlink in the project to a folder outside it, and one to a file in it: the real path
        // isn't the typed one.
        std::os::unix::fs::symlink(&away, shop.join("docs")).unwrap();
        std::os::unix::fs::symlink(shop.join("src"), shop.join("code")).unwrap();
        let other = at(&root.join("wt/shop-other/a.rs"));
        let up = format!("{}/../../away/x", at(&shop));
        for outside in ["docs/notes.md", "docs", "code/app.rs", "/Users/me/.ssh/config", other.as_str(), up.as_str(), "../secrets.env", "~/.zshrc", "./../x"] {
            assert_eq!(asked_target(outside, project), (outside.to_string(), true), "{outside}");
        }
        // Cut short, or of more than one line: never the whole path, so never inside. Cut, this
        // one would read as a file in the project.
        let long = format!("{}/{}/../../../etc/x", at(&shop), "a".repeat(450));
        let cut = format!("{}…", long.chars().take(400).collect::<String>());
        assert_eq!(asked_target(&cut, project), (cut.clone(), true));
        assert_eq!(asked_target(&long, project), (long.clone(), true));
        assert!(asked_target("src/app.rs\n../../x", project).1);
        assert!(asked_target("src/app.rs…", project).1);
        // A project folder that can't be resolved: nothing is said to be in it.
        assert_eq!(asked_target("src/app.rs", Some(std::path::Path::new("/no/such/folder"))), ("src/app.rs".to_string(), true));
        // With no project folder known, nothing is shortened or said to be outside.
        assert_eq!(asked_target("/Users/me/.ssh/config", None), ("/Users/me/.ssh/config".to_string(), false));
        assert_eq!(asked_target("", project), (String::new(), false));
    }

    /// /tmp and /private/tmp are one folder on macOS only.
    #[test]
    #[cfg(target_os = "macos")]
    fn private_tmp_is_tmp_on_a_mac() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let shop = dir.path().join("shop");
        std::fs::create_dir_all(&shop).unwrap();
        let shop = std::path::Path::new("/tmp").join(shop.strip_prefix("/private/tmp").or_else(|_| shop.strip_prefix("/tmp")).unwrap());
        let private = format!("/private{}/a.rs", shop.display());
        assert_eq!(asked_target(&private, Some(&shop)), ("a.rs".to_string(), false));
    }

    #[test]
    fn a_missing_file_gets_a_plain_reason() {
        assert_eq!(plain_reason("cat: x.json: No such file or directory"), Some("A file or folder it named doesn't exist."));
        assert_eq!(plain_reason("zsh: command not found: pnpm"), Some("That command isn't installed, or isn't on the PATH."));
        assert_eq!(plain_reason("Exit code 1"), None);
    }

    #[test]
    fn a_failed_commands_error_lines_are_red() {
        let text = " ✓ cart.test.ts\n × refunds\nTests  1 failed";
        let red: Vec<&str> = error_lines(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(red, [" × refunds", "Tests  1 failed"]);
        assert_eq!(error_lines("exit 1"), vec![std::ops::Range { start: 0, end: 6 }]);
    }
}
