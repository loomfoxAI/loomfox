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
use crate::shell::Shell;
use crate::shell::molecules::chat;
use crate::shell::molecules::foxes::fox_avatar;
use crate::shell::organisms::selectable_text;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::{
    BRAIN, CHEVRON_DOWN, CHEVRON_RIGHT, CIRCLE, CIRCLE_CHECK, CIRCLE_X, COPY, EXTERNAL_LINK, FILE_TEXT, GLOBE, LAYERS, PENCIL, ROUTE, SEARCH,
    SQUARE_TERMINAL, icon,
};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// Traces already read, re-read only when their files grow.
static TRACES: LazyLock<Mutex<loomfox_core::run_trace::Cache>> = LazyLock::new(Default::default);

/// A trace shows at most this many rows before "N earlier steps".
const SHOWN: usize = 8;

/// Codex rollouts found by thread id, and when a lookup found none (looked for again after
/// [`LOOK_AGAIN`]: Codex writes the file once its first turn starts).
static ROLLOUTS: LazyLock<Mutex<std::collections::HashMap<String, Result<std::path::PathBuf, u64>>>> = LazyLock::new(Default::default);
const LOOK_AGAIN: u64 = 10;

/// Run `run`'s trace: a Claude Code session's transcripts, or a Codex session's rollout (found by
/// the thread id its notify reported, under `CODEX_HOME`). Empty without either.
pub(in crate::shell) fn trace_of(run: &DispatchView) -> Trace {
    let Some(session) = run.session.as_ref() else { return Trace::default() };
    // Steps without an end run only mid-turn: an agent at its prompt after Stop runs nothing.
    let live = matches!(run.turn(), Turn::Working { .. } | Turn::Asking);
    trace_of_session(session, live)
}

/// [`trace_of`] for a session read from its file: `live` while its agent is mid-turn (its steps
/// without an end still run).
pub(in crate::shell) fn trace_of_session(session: &loomfox_core::usage::Session, live: bool) -> Trace {
    if session.agent == "codex" {
        let Some(rollout) = session.conversation.as_deref().and_then(codex_rollout) else { return Trace::default() };
        return TRACES.lock().map(|mut cache| cache.read(&[rollout], &session.file, live, true)).unwrap_or_default();
    }
    TRACES.lock().map(|mut cache| cache.read(&session.transcripts, &session.file, live, false)).unwrap_or_default()
}

/// Codex's rollout for conversation `thread`, looked up at most every [`LOOK_AGAIN`] seconds
/// while there is none.
fn codex_rollout(thread: &str) -> Option<std::path::PathBuf> {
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

/// A row's words: the bold part, a mono part (a command) after it, and the dim part.
struct Words {
    bold: String,
    mono: Option<String>,
    dim: Option<String>,
}

fn words(bold: impl Into<String>, mono: Option<String>, dim: Option<String>) -> Words {
    Words { bold: bold.into(), mono, dim }
}

/// How long, for a folded row: "18s", "2m".
fn took(secs: Option<u64>) -> Option<String> {
    secs.filter(|secs| *secs > 0).map(chat::short_elapsed)
}

/// `path` inside `worktree`, else as it is.
fn short_path(path: &str, worktree: Option<&std::path::Path>) -> String {
    worktree
        .and_then(|worktree| std::path::Path::new(path).strip_prefix(worktree).ok())
        .map(|rest| rest.display().to_string())
        .filter(|rest| !rest.is_empty())
        .unwrap_or_else(|| path.to_string())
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
            .child(icon(if shown == label { COPY } else { CIRCLE_CHECK }).size(px(13.0)))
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
                        .child(div().font_family(self.mono.clone()).child(lang.unwrap_or("code").to_string()))
                        .child(div().ml_auto().child(copy))
                )
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(10.0))
                        .font_family(self.mono.clone())
                        .text_size(px(12.0))
                        .line_height(px(19.5))
                        .text_color(theme.foreground.opacity(0.85))
                        .child(selectable_text::text(&self.ch.select, format!("{key}-code"), StyledText::new(SharedString::from(code.to_string())))),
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
        let color = match state {
            State::Running => brand::working(),
            State::Failed => brand::failed(),
            State::Done | State::Stopped => theme.foreground,
        };
        let chevron = div()
            .flex_none()
            .w(px(16.0))
            .flex()
            .justify_center()
            .children(more.then(|| icon(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }).size(px(12.0)).text_color(theme.muted_foreground)));
        // The bold words, the command in mono, then the dim words: each its own selectable piece.
        let line = div()
            .min_w_0()
            .flex()
            .items_baseline()
            .gap_1()
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(color).child(selectable_text::text(
                &self.ch.select,
                format!("{key}-b"),
                StyledText::new(SharedString::from(words.bold)),
            )))
            .children(words.mono.map(|mono| {
                div().min_w_0().truncate().font_family(self.mono.clone()).text_size(px(12.0)).text_color(color).child(selectable_text::text(
                    &self.ch.select,
                    format!("{key}-m"),
                    StyledText::new(SharedString::from(mono)),
                ))
            }))
            .children(words.dim.map(|dim| {
                div().flex_none().ml_1().text_color(theme.muted_foreground).font_features(crate::tokens::fonts::numeric()).child(selectable_text::text(
                    &self.ch.select,
                    format!("{key}-d"),
                    StyledText::new(SharedString::from(dim)),
                ))
            }));
        let row = div()
            .id(SharedString::from(key.to_string()))
            .flex()
            .items_center()
            .gap_2()
            .py(px(3.0))
            .min_w_0()
            .text_size(px(13.0))
            .text_color(theme.muted_foreground)
            .child(chevron)
            .child(div().flex_none().w(px(16.0)).flex().justify_center().child(mark))
            .child(line);
        let row = if more {
            let toggle = key.to_string();
            row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let now = !this.trace_row_open(&toggle, open);
                this.ch.trace_open.insert(toggle.clone(), now);
                cx.notify();
            }))
        } else {
            row
        };
        probed(key.to_string(), row)
    }

    /// A test command's rows: "Ran `cargo test` · 12 passed" folded, or "Ran 5 tests, 1 failed"
    /// open with each file (a failing one open with its tests and what the failed one said),
    /// then the first failure's error and stack trace, its framework frames folded.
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
        let more = !tests.suites.is_empty();
        let mut out = Vec::new();
        let row = if failed {
            let label = format!("Ran {}, {} failed", crate::shell::templates::companies::plural(tests.total(), "test", "tests"), tests.failed);
            self.trace_row(key, more, open, self.trace_mark(key, State::Failed, SQUARE_TERMINAL, theme, cx), State::Failed, words(label, None, None), theme, cx)
        } else {
            let passed = format!("{} passed", tests.passed);
            let dim = match took(secs) {
                Some(took) => format!("{passed} · {took}"),
                None => passed,
            };
            self.trace_row(key, more, open, self.trace_mark(key, State::Done, SQUARE_TERMINAL, theme, cx), State::Done, words("Ran", Some(command.to_string()), Some(dim)), theme, cx)
        };
        out.push(row);
        if open && more {
            let mut suites = Vec::new();
            for (ix, suite) in tests.suites.iter().enumerate() {
                let suite_key = format!("{key}-s{ix}");
                let bad = suite.failed > 0;
                let suite_open = self.trace_row_open(&suite_key, bad);
                let count = suite.count.max(suite.cases.len());
                let dim = if bad {
                    format!("{}, {} failed", crate::shell::templates::companies::plural(count, "test", "tests"), suite.failed)
                } else {
                    crate::shell::templates::companies::plural(count, "test", "tests")
                };
                let state = if bad { State::Failed } else { State::Done };
                let mark = self.trace_mark(&suite_key, state, CIRCLE_CHECK, theme, cx);
                suites.push(self.trace_row(&suite_key, !suite.cases.is_empty(), suite_open, mark, state, words(suite.name.clone(), None, Some(dim)), theme, cx));
                if suite_open {
                    let mut cases = Vec::new();
                    for (n, case) in suite.cases.iter().enumerate() {
                        let case_key = format!("{suite_key}-c{n}");
                        let state = if case.passed { State::Done } else { State::Failed };
                        let mark = self.trace_mark(&case_key, state, CIRCLE_CHECK, theme, cx);
                        cases.push(self.trace_row(&case_key, false, false, mark, state, words(case.name.clone(), None, None), theme, cx));
                        if let Some(message) = case.message.as_deref().filter(|_| !case.passed) {
                            cases.push(Self::trace_nest(vec![self.trace_output(&case_key, message, true, theme)]));
                        }
                    }
                    suites.push(Self::trace_nest(cases));
                }
            }
            out.push(Self::trace_nest(suites));
        }
        if let Some(trace) = tests.trace.as_ref().filter(|_| failed) {
            let trace_key = format!("{key}-trace");
            let trace_open = self.trace_row_open(&trace_key, true);
            // The error in mono, so a long one truncates in its row.
            let mark = self.trace_mark(&trace_key, State::Failed, CIRCLE_X, theme, cx);
            out.push(self.trace_row(&trace_key, !trace.frames.is_empty(), trace_open, mark, State::Failed, words("Failed:", Some(trace.error.clone()), None), theme, cx));
            if trace_open && !trace.frames.is_empty() {
                let (framework, own): (Vec<_>, Vec<_>) = trace.frames.iter().partition(|frame| frame.framework);
                let mut rows: Vec<AnyElement> = own
                    .iter()
                    .enumerate()
                    .map(|(n, frame)| {
                        let frame_key = format!("{trace_key}-f{n}");
                        let mark = icon(FILE_TEXT).size(px(13.0)).text_color(theme.muted_foreground).into_any_element();
                        let (bold, mono) = match &frame.function {
                            Some(function) => (function.clone(), frame.location.clone()),
                            None => (frame.location.clone(), String::new()),
                        };
                        self.frame_row(&frame_key, mark, &bold, &mono, theme)
                    })
                    .collect();
                if !framework.is_empty() {
                    let fw_key = format!("{trace_key}-fw");
                    let fw_open = self.trace_row_open(&fw_key, false);
                    let mark = icon(LAYERS).size(px(13.0)).text_color(theme.muted_foreground).into_any_element();
                    let label = crate::shell::templates::companies::plural(framework.len(), "framework frame", "framework frames");
                    rows.push(self.trace_row(&fw_key, true, fw_open, mark, State::Done, words(label, None, None), theme, cx));
                    if fw_open {
                        let frames = framework
                            .iter()
                            .enumerate()
                            .map(|(n, frame)| {
                                let mark = icon(FILE_TEXT).size(px(13.0)).text_color(theme.muted_foreground).into_any_element();
                                self.frame_row(&format!("{fw_key}-{n}"), mark, frame.function.as_deref().unwrap_or_default(), &frame.location, theme)
                            })
                            .collect();
                        rows.push(Self::trace_nest(frames));
                    }
                }
                out.push(Self::trace_nest(rows));
            }
        }
        out
    }

    /// A stack frame: its function in mono, then where, dim.
    fn frame_row(&self, key: &str, mark: AnyElement, function: &str, location: &str, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .py(px(2.0))
            .min_w_0()
            .font_family(self.mono.clone())
            .text_size(px(12.0))
            .child(div().flex_none().w(px(16.0)).flex().justify_center().child(mark))
            .child(div().flex_none().text_color(theme.foreground).child(selectable_text::text(&self.ch.select, format!("{key}-fn"), StyledText::new(SharedString::from(function.to_string())))))
            .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(selectable_text::text(&self.ch.select, format!("{key}-at"), StyledText::new(SharedString::from(location.to_string())))))
            .into_any_element()
    }

    /// The mark for a state: the spinner while it runs, else `still` in the row's colour.
    fn trace_mark(&self, key: &str, state: State, still: &'static [u8], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match state {
            State::Running => chat::spin(format!("{key}-spin"), theme, cx),
            State::Failed => icon(CIRCLE_X).size(px(14.0)).text_color(brand::failed()).into_any_element(),
            State::Done | State::Stopped => icon(still).size(px(14.0)).text_color(theme.muted_foreground).into_any_element(),
        }
    }

    /// What is under an open row, indented under its words.
    fn trace_nest(children: Vec<AnyElement>) -> AnyElement {
        div().pl(px(24.0)).pt(px(2.0)).pb_1().flex().flex_col().gap(px(2.0)).children(children).into_any_element()
    }

    /// One selectable line under a step: "No output", its exit code, why it failed.
    fn trace_note(&self, key: String, text: String, theme: &Theme, mono: bool) -> AnyElement {
        div()
            .max_w(px(620.0))
            .when(mono, |this| this.font_family(self.mono.clone()).text_color(theme.foreground.opacity(0.85)))
            .text_size(px(12.0))
            .line_height(px(19.5))
            .when(!mono, |this| this.text_color(theme.muted_foreground))
            .child(selectable_text::text(&self.ch.select, key, StyledText::new(SharedString::from(text))))
            .into_any_element()
    }

    /// A command's output, in mono, in its own well; red when it failed.
    fn trace_output(&self, key: &str, text: &str, failed: bool, theme: &Theme) -> AnyElement {
        div()
            .max_w(px(620.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(brand::panel())
            .font_family(self.mono.clone())
            .text_size(px(12.0))
            .line_height(px(19.5))
            .text_color(theme.foreground.opacity(0.85))
            .overflow_hidden()
            .child(selectable_text::text(
                &self.ch.select,
                format!("{key}-out"),
                StyledText::new(SharedString::from(text.to_string())).with_highlights(if failed {
                    error_lines(text).into_iter().map(|range| (range, gpui::HighlightStyle { color: Some(brand::failed()), ..Default::default() })).collect()
                } else {
                    Vec::new()
                }),
            ))
            .into_any_element()
    }

    /// Run `run`'s trace as rows, under its key `key` (unique on screen). None when it has
    /// nothing to show (an agent with no transcript Loomfox reads, or one that did nothing yet).
    pub(in crate::shell) fn trace_view(&self, company: &CompanyView, run: &DispatchView, trace: &Trace, key: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let worktree = run.session.as_ref().and_then(|session| session.worktree.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        let items: Vec<(usize, &Item)> = trace
            .items
            .iter()
            .enumerate()
            // A search's own row: its pages are the sources.
            .filter(|(_, item)| !matches!(item, Item::Call { tool, .. } if tool == "WebSearch"))
            .collect();
        let all_key = format!("{key}-all");
        let hidden = if self.trace_row_open(&all_key, false) { 0 } else { items.len().saturating_sub(SHOWN) };
        if hidden > 0 {
            let words = words(crate::shell::templates::companies::plural(hidden, "earlier step", "earlier steps"), None, None);
            let mark = icon(LAYERS).size(px(14.0)).text_color(theme.muted_foreground).into_any_element();
            rows.push(self.trace_row(&all_key, true, false, mark, State::Done, words, theme, cx));
        }
        for (ix, item) in items.into_iter().skip(hidden) {
            let row_key = format!("{key}-{ix}");
            rows.extend(self.trace_item(company, run, item, &row_key, worktree.as_deref(), theme, cx));
        }
        rows.extend(self.handed_out(company, run, key, theme, cx));
        // The whole run's log, always there (not only on hover), so a failure can be copied.
        if !rows.is_empty() {
            rows.push(div().pl(px(24.0)).py_1().child(copy_button(format!("{key}-copylog"), "Copy log", trace.log(), theme, cx)).into_any_element());
        }
        (!rows.is_empty()).then(|| div().mt_1().max_w(px(640.0)).flex().flex_col().children(rows).into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn trace_item(
        &self,
        company: &CompanyView,
        run: &DispatchView,
        item: &Item,
        key: &str,
        worktree: Option<&std::path::Path>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = self.trace_row_open(key, item.open());
        let more = item.has_more();
        let mut out = Vec::new();
        match item {
            Item::Thinking { secs, text, state } => {
                let (label, mark) = match state {
                    State::Running => ("Thinking".to_string(), chat::spin(format!("{key}-spin"), theme, cx)),
                    _ => (
                        match took(*secs) {
                            Some(secs) => format!("Thought for {secs}"),
                            None => "Thought".to_string(),
                        },
                        icon(BRAIN).size(px(14.0)).text_color(theme.muted_foreground).into_any_element(),
                    ),
                };
                out.push(self.trace_row(key, more, open, mark, *state, words(label, None, None), theme, cx));
                if open && more {
                    out.push(Self::trace_nest(vec![
                        div()
                            .max_w(px(520.0))
                            .text_size(px(13.0))
                            .line_height(px(19.5))
                            .text_color(theme.muted_foreground)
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
                let shown = if command { target.clone() } else { format!("{tool} {}", short_path(target, worktree)) };
                if *ask == Some(Ask::Waiting) && *state == State::Running {
                    out.push(self.confirmation(company, run, &shown, command, key, theme, cx));
                    return out;
                }
                let (label, dim, mark_icon) = match (state, ask) {
                    (_, Some(Ask::Denied)) => ("Didn’t run", Some("denied by you".to_string()), CIRCLE_X),
                    // Nobody answered before the run ended: it didn't run, and nobody said no.
                    (_, Some(Ask::Unanswered)) => ("Didn’t run", None, CIRCLE_X),
                    (State::Running, _) => ("Running", None, SQUARE_TERMINAL),
                    (State::Failed, _) => ("Failed to run", None, CIRCLE_X),
                    (State::Stopped, _) => ("Didn’t finish", None, SQUARE_TERMINAL),
                    (State::Done, Some(Ask::Approved)) => ("Ran", Some("approved by you".to_string()), SQUARE_TERMINAL),
                    (State::Done, _) => ("Ran", took(*secs), SQUARE_TERMINAL),
                };
                let mark = match (state, ask) {
                    (_, Some(Ask::Denied | Ask::Unanswered)) => icon(CIRCLE_X).size(px(14.0)).text_color(theme.muted_foreground).into_any_element(),
                    _ => self.trace_mark(key, *state, mark_icon, theme, cx),
                };
                let unrun = matches!(ask, Some(Ask::Denied | Ask::Unanswered));
                let more = more && !unrun;
                out.push(self.trace_row(key, more, open, mark, if unrun { State::Done } else { *state }, words(label, Some(shown), dim), theme, cx));
                if open && more {
                    let failed = *state == State::Failed;
                    // The row cuts a long command short; here it is whole, wrapped.
                    let mut nest = Vec::new();
                    if command {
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
                    nest.push(copy_button(format!("{key}-copy"), "Copy", item.log(), theme, cx));
                    out.push(Self::trace_nest(nest));
                }
            },
            Item::Files { verb, targets, state } => {
                let n = targets.len();
                let label = match (verb, state) {
                    (FilesVerb::Read, State::Running) => "Reading the project files".to_string(),
                    (FilesVerb::Read, _) => "Read the project files".to_string(),
                    (FilesVerb::Edit, State::Running) => match targets.last() {
                        Some(file) => format!("Editing {}", short_path(file, worktree)),
                        None => "Editing files".to_string(),
                    },
                    (FilesVerb::Edit, _) => crate::shell::templates::companies::plural(n, "file edited", "files edited"),
                };
                let dim = (*verb == FilesVerb::Read && *state != State::Running).then(|| crate::shell::templates::companies::plural(n, "step", "steps"));
                let still = if *verb == FilesVerb::Read { SEARCH } else { PENCIL };
                let mark = self.trace_mark(key, *state, still, theme, cx);
                out.push(self.trace_row(key, more, open, mark, *state, words(label, None, dim), theme, cx));
                if open {
                    let rows = targets
                        .iter()
                        .enumerate()
                        .map(|(k, target)| {
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .py(px(1.0))
                                .font_family(self.mono.clone())
                                .text_size(px(12.0))
                                .text_color(theme.foreground.opacity(0.85))
                                .child(icon(FILE_TEXT).size(px(13.0)).text_color(theme.muted_foreground))
                                .child(div().min_w_0().truncate().child(selectable_text::text(
                                    &self.ch.select,
                                    format!("{key}-f{k}"),
                                    StyledText::new(SharedString::from(short_path(target, worktree))),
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
                    let live = matches!(run.turn(), Turn::Working { .. });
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
    fn confirmation(&self, company: &CompanyView, run: &DispatchView, shown: &str, command: bool, key: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let who = run.worker.as_deref().and_then(|id| company.profile(id)).map(|fox| fox.name.clone()).unwrap_or_default();
        let place = company.projects.iter().find(|project| project.id == run.project).map(|project| project.name.clone()).unwrap_or_else(|| run.project.clone());
        let line = if who.is_empty() { format!("in {place}") } else { format!("{who} · in {place}") };
        let waiting = run.session.as_ref().and_then(|session| company.home.runs.iter().find(|view| view.file == session.file)).cloned();
        let (verb, what) = if command { ("Run", shown.to_string()) } else { ("Allow", shown.to_string()) };
        let answer = waiting.map(|view| {
            probed(
                format!("{key}-answer"),
                Button::new(SharedString::from(format!("{key}-answer")), "Answer")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Sm)
                    .rounded_full()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.need_action(crate::shell::templates::companies::NeedAction::Answer(view.clone()), window, cx);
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
                                .child(div().flex_none().child(verb))
                                .child(div().min_w_0().truncate().font_family(self.mono.clone()).text_size(px(13.0)).child(selectable_text::text(
                                    &self.ch.select,
                                    format!("{key}-what"),
                                    StyledText::new(SharedString::from(format!("{what}?"))),
                                ))),
                        )
                        .child(div().mt_0p5().text_xs().text_color(theme.muted_foreground).child(line))
                        .children(answer.map(|answer| div().mt(px(10.0)).flex().gap_2().child(answer))),
                )
                .child(div().flex_none().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(brand::fox_orange()).child("Needs you")),
        )
    }

    /// Work `run`'s bot handed to other bots while it ran: "Fern is working on it · ALX-14 ·
    /// from Wren" with Fern's latest steps under it, then "Fern finished ALX-14 · 3 commands ·
    /// 2m", which opens the task.
    fn handed_out(&self, company: &CompanyView, run: &DispatchView, key: &str, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(by) = run.worker.as_deref() else { return Vec::new() };
        let until = run.ended.unwrap_or(u64::MAX);
        let from = company.profile(by).map(|fox| fox.name.clone()).unwrap_or_else(|| by.to_string());
        let now = loomfox_core::time::now_secs();
        company
            .home
            .dispatches
            .iter()
            .filter(|other| other.n != run.n && other.by.as_deref() == Some(by) && other.started >= run.started && other.started <= until)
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
                let turn = other.turn();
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
                            .text_color(if state == State::Running { brand::working() } else { theme.foreground })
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
                        .flat_map(|(ix, item)| self.trace_item(company, other, item, &format!("{sub_key}-{ix}"), worktree.as_deref(), theme, cx))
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
        match run.turn() {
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
        let now = loomfox_core::time::now_secs();
        let (words, step) = working_words(trace, since, now);
        let stop = run.session.as_ref().and_then(|session| self.current_company()?.home.runs.iter().find(|view| view.file == session.file).cloned());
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
            .children(stop.map(|stop| {
                probed(
                    format!("{key}-stop"),
                    Button::new(SharedString::from(format!("{key}-stop")), "Stop")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.co.stop = Some(stop.clone());
                            cx.notify();
                        })),
                )
            }))
            .into_any_element()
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
