//! What a bot's edits changed, in any chat: an edits row that opens to the changed lines, and the
//! one line over an answer that says which files its turn changed ("Changed 3 files · +12 −4").
//! Drawn from the pieces the boards have: a trace line, and the diff card a task's edit opens to.

use std::path::Path;

use gpui::{AnyElement, Context, HighlightStyle, Hsla, SharedString, StyledText, div, prelude::*, px};

use loomfox_core::review::LineKind;
use loomfox_core::run_diff::{ChangeKind, ChangedFile, FileChange, by_file};
use loomfox_core::run_trace::{FilesVerb, Item, State, Trace};

use super::model;
use super::trace::{self as ai, Words, dim, kids, words};
use crate::shell::Shell;
use crate::shell::organisms::selectable_text;
use crate::shell::pages::onboarding::probed;
use crate::tokens::brand;
use crate::tokens::icons::PENCIL;
use crate::tokens::theme::Theme;

/// The lines a diff shows before "Show N more lines".
const FIRST: usize = 20;
/// A diff line's height: its numbers, marks and washes line up by it.
const LINE: f32 = 20.0;

/// `path` as a chat names it: inside the folder its run works in, else its name alone. Never an
/// absolute path, and nothing in it that prints as something else (shown as an escape).
pub(in crate::shell) fn file_name(path: &str, worktree: Option<&Path>) -> String {
    loomfox_core::visible::escaped(&plain_name(path, worktree))
}

fn plain_name(path: &str, worktree: Option<&Path>) -> String {
    let full = Path::new(path);
    // macOS names one folder both /tmp and /private/tmp.
    let plain = |path: &Path| path.strip_prefix("/private").map(|rest| Path::new("/").join(rest)).unwrap_or_else(|_| path.to_path_buf());
    let inside = worktree.and_then(|worktree| plain(full).strip_prefix(plain(worktree)).ok().map(|rest| rest.display().to_string())).filter(|rest| !rest.is_empty());
    match inside {
        Some(inside) => inside,
        None if full.is_absolute() || path.starts_with('~') => full.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        None => path.to_string(),
    }
}

/// "+6 −2"; None when no line changed.
fn counts(added: usize, removed: usize) -> Option<String> {
    (added + removed > 0).then(|| format!("+{added} −{removed}"))
}

/// Whether a change of `file` is still being made.
fn running(file: &ChangedFile) -> bool {
    file.changes.iter().any(|change| change.state == State::Running)
}

/// A changed file's words: what happened to it, its name, its lines.
fn file_words(file: &ChangedFile, worktree: Option<&Path>) -> Words {
    let name = file_name(&file.path, worktree);
    let (now, done) = match file.kind {
        ChangeKind::Added => ("turn.creating", "turn.created"),
        ChangeKind::Edited => ("turn.editing", "turn.edited"),
        ChangeKind::Written => ("turn.writing", "turn.wrote"),
        ChangeKind::Deleted => ("turn.deleting", "turn.deleted"),
        ChangeKind::Moved(_) => ("turn.renaming", "turn.renamed"),
    };
    let shown = match &file.kind {
        ChangeKind::Moved(from) => format!("{} → {name}", file_name(from, worktree)),
        _ => name,
    };
    words(t!(if running(file) { now } else { done }).to_string(), Some(shown), counts(file.added, file.removed))
}

/// The words for edits of `targets` that changed nothing, and how that went: "Tried to edit a.rs ·
/// failed", "Asked to edit a.rs · denied by you".
fn unmade_words(targets: &[String], last: &FileChange, worktree: Option<&Path>) -> Words {
    let (one, many, how) = if last.denied {
        ("turn.asked_edit", "turn.asked_edit_n", "turn.denied")
    } else if last.state == State::Failed {
        ("turn.tried_edit", "turn.tried_edit_n", "turn.failed")
    } else {
        ("turn.tried_edit", "turn.tried_edit_n", "turn.stopped")
    };
    let how = Some(t!(how).to_string());
    match targets {
        [target] => words(t!(one).to_string(), Some(file_name(target, worktree)), how),
        _ => words(t!(many, files = crate::i18n::count(targets.len(), "turn.files")).into_owned(), None, how),
    }
}

/// Whether `file`'s row has something under it: its lines, or why there are none.
fn opens_to_lines(file: &ChangedFile) -> bool {
    file.kind == ChangeKind::Deleted || file.changes.iter().any(|change| change.binary || change.cut > 0 || !change.hunks.is_empty())
}

/// The newest edits row of turn `turn` (of the whole run when None): open while its bot works.
pub(in crate::shell) fn newest_edit(trace: &Trace, turn: Option<usize>) -> Option<usize> {
    trace.items.iter().enumerate().rev().find_map(|(ix, item)| {
        let here = turn.is_none_or(|turn| trace.meta.get(ix).is_some_and(|meta| meta.turn == turn));
        (here && matches!(item, Item::Files { verb: FilesVerb::Edit, .. })).then_some(ix)
    })
}

impl Shell {
    /// An edits row and what it opens to: one file's changed lines, or each file's row over its
    /// own. `newest`: it is the last thing its bot changed, and the bot still works.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn edit_rows(&self, item: &Item, key: &str, worktree: Option<&Path>, newest: bool, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Item::Files { targets, changes, state, .. } = item else { return Vec::new() };
        let files = by_file(changes);
        // What came of nothing, a file at a time, with how its last try went.
        let unmade: Vec<(&String, &FileChange)> = targets
            .iter()
            .filter(|target| loomfox_core::run_trace::unmade(changes, target).is_some())
            .filter_map(|target| changes.iter().rev().find(|change| change.path == **target).map(|change| (target, &**change)))
            .collect();
        let mark = |this: &Self, key: &str, state: State, cx: &mut Context<Self>| this.ai_mark(key, state, PENCIL, theme, cx);
        let failed = unmade.iter().filter(|(_, change)| change.state == State::Failed).count();
        let with_failed = |mut words: Words| {
            if failed > 0 {
                words.dim = Some(words.dim.into_iter().chain([t!("turn.failed_n", n = failed).into_owned()]).collect::<Vec<_>>().join(" · "));
            }
            words
        };
        let head = match (files.as_slice(), unmade.last()) {
            ([], Some((_, last))) => unmade_words(&unmade.iter().map(|(target, _)| (*target).clone()).collect::<Vec<_>>(), last, worktree),
            ([], None) => return Vec::new(),
            ([file], _) => with_failed(file_words(file, worktree)),
            (many, _) => {
                let (added, removed) = many.iter().fold((0, 0), |(added, removed), file| (added + file.added, removed + file.removed));
                let paths: Vec<String> = many.iter().map(|file| file.path.clone()).collect();
                let (bold, mono, dim) = model::edit_words(&paths, Some((added, removed)), *state == State::Running);
                with_failed(words(bold, mono, dim))
            },
        };
        let alone = files.len() + unmade.len() == 1;
        let more = if alone { files.first().is_some_and(opens_to_lines) } else { true };
        let open = more && self.ai_open(key, newest || model::opens(item));
        // A failed edit beside made ones says so in its own row; the made ones aren't red.
        let state = if *state == State::Failed && !files.is_empty() { State::Done } else { *state };
        let mut out = vec![self.ai_line(key, more, open, mark(self, key, state, cx), state, head, false, cx)];
        if !open {
            return out;
        }
        let inner = match files.as_slice() {
            [file] if alone => vec![self.file_diff(key, file, cx)],
            files => {
                let mut rows = self.file_rows(files, key, worktree, newest, theme, cx);
                for (n, (target, change)) in unmade.iter().enumerate() {
                    let key = format!("{key}-u{n}");
                    let mark = mark(self, &key, change.state, cx);
                    rows.push(self.ai_line(&key, false, false, mark, change.state, unmade_words(std::slice::from_ref(*target), change, worktree), true, cx));
                }
                rows
            },
        };
        out.push(kids(inner));
        out
    }

    /// Each of `files` as a row that opens to its changed lines; the one changed last open while
    /// its bot works (`live`).
    fn file_rows(&self, files: &[ChangedFile], key: &str, worktree: Option<&Path>, live: bool, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for (n, file) in files.iter().enumerate() {
            let key = format!("{key}-f{n}");
            let more = opens_to_lines(file);
            let open = more && self.ai_open(&key, live && n + 1 == files.len());
            let state = if running(file) { State::Running } else { State::Done };
            let mark = self.ai_mark(&key, state, PENCIL, theme, cx);
            rows.push(self.ai_line(&key, more, open, mark, state, file_words(file, worktree), true, cx));
            if open {
                rows.push(kids(vec![self.file_diff(&key, file, cx)]));
            }
        }
        rows
    }

    /// The line that says which files turn `turn` changed, always there without its steps opened:
    /// "Changed 3 files · +12 −4", or the one file's own row. It opens to their changed lines, and
    /// is open while the bot works (`live`). Nothing when no file changed.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn changed_rows(&self, files: &[ChangedFile], worktree: Option<&Path>, live: bool, key: &str, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key = format!("{key}-changed");
        let (head, more) = match files {
            [] => return Vec::new(),
            [file] => (file_words(file, worktree), opens_to_lines(file)),
            many => {
                let (added, removed) = many.iter().fold((0, 0), |(added, removed), file| (added + file.added, removed + file.removed));
                (words(t!("turn.changed_n", files = crate::i18n::count(many.len(), "turn.files")).into_owned(), None, counts(added, removed)), true)
            },
        };
        let state = if live && files.iter().any(running) { State::Running } else { State::Done };
        let open = more && self.ai_open(&key, live);
        let mark = self.ai_mark(&key, state, PENCIL, theme, cx);
        let mut out = vec![self.ai_line(&key, more, open, mark, state, head, false, cx)];
        if open {
            let inner = match files {
                [file] => vec![self.file_diff(&key, file, cx)],
                many => self.file_rows(many, &key, worktree, live, theme, cx),
            };
            out.push(kids(inner));
        }
        out
    }
    /// A file's changed lines in one card: removed red, added green, each with its number when the
    /// agent's record says it. Long ones show their first [`FIRST`] with "Show N more lines"; what
    /// wasn't kept is counted. Lines stay whole and scroll sideways inside the card.
    fn file_diff(&self, key: &str, file: &ChangedFile, cx: &mut Context<Self>) -> AnyElement {
        let kept: usize = file.changes.iter().map(|change| change.kept()).sum();
        let cut: usize = file.changes.iter().map(|change| change.cut).sum();
        let more_key = format!("{key}-more");
        let all = self.ai_open(&more_key, false);
        let shown = if all { kept } else { kept.min(FIRST) };
        let mut left = shown;
        let mut parts: Vec<AnyElement> = Vec::new();
        for (n, hunk) in file.changes.iter().flat_map(|change| &change.hunks).enumerate() {
            if left == 0 {
                break;
            }
            let lines = &hunk.lines[..hunk.lines.len().min(left)];
            left -= lines.len();
            parts.push(self.hunk(&format!("{key}-h{n}"), &hunk.header, lines, n > 0));
        }
        let mut notes: Vec<String> = Vec::new();
        if file.changes.iter().any(|change| change.binary) {
            notes.push(t!("turn.diff_binary").to_string());
        } else if file.kind == ChangeKind::Deleted && kept == 0 && cut == 0 {
            notes.push(t!("turn.diff_deleted").to_string());
        }
        if cut > 0 && shown == kept {
            notes.push(t!("turn.diff_cut", lines = crate::i18n::count(cut, "turn.lines_more")).into_owned());
        }
        let foot = |child: AnyElement| div().px(px(12.0)).py(px(7.0)).text_size(px(12.5)).text_color(dim()).child(child).into_any_element();
        let more = (shown < kept).then(|| {
            let toggle = more_key.clone();
            let label = t!("turn.show_more", lines = crate::i18n::count(kept - shown, "turn.lines_more")).into_owned();
            foot(probed(
                more_key.clone(),
                div()
                    .id(SharedString::from(more_key.clone()))
                    .cursor_pointer()
                    .text_color(gpui::rgb(0xAAA9AD))
                    .font_features(crate::tokens::fonts::numeric())
                    .hover(|this| this.text_color(ai::ink()))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ch.trace_open.insert(toggle.clone(), true);
                        cx.notify();
                    })),
            ))
        });
        probed(
            format!("{key}-diff"),
            div()
                .w_full()
                .rounded(px(14.0))
                .bg(ai::well())
                .overflow_hidden()
                .when(!parts.is_empty(), |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("{key}-diff-scroll")))
                            .w_full()
                            .overflow_x_scroll()
                            .flex()
                            .child(div().flex_none().min_w_full().py(px(6.0)).flex().flex_col().children(parts)),
                    )
                })
                .children(more)
                .children(notes.into_iter().map(|note| foot(div().font_features(crate::tokens::fonts::numeric()).child(note).into_any_element()))),
        )
    }

    /// Lines of one place in a file. One text each for the numbers, the marks and the code, over a
    /// wash for every run of changed lines, so a long diff is a few elements and selects as text.
    fn hunk(&self, key: &str, header: &str, lines: &[loomfox_core::review::DiffLine], apart: bool) -> AnyElement {
        let look = |kind: LineKind| -> (Option<Hsla>, Hsla, Hsla) {
            match kind {
                LineKind::Removed => (Some(gpui::rgba(0xF26D6D17).into()), gpui::rgb(0xD99A9A).into(), brand::failed()),
                LineKind::Added => (Some(gpui::rgba(0x9FD8A814).into()), gpui::rgb(0xD6ECD9).into(), gpui::rgb(0x9FD8A8).into()),
                LineKind::Context => (None, gpui::rgb(0xCFCFD2).into(), dim()),
            }
        };
        let (mut numbers, mut marks, mut code) = (String::new(), String::new(), String::new());
        let (mut mark_colors, mut code_colors) = (Vec::new(), Vec::new());
        let mut washes: Vec<(LineKind, usize)> = Vec::new();
        for (n, line) in lines.iter().enumerate() {
            if n > 0 {
                numbers.push('\n');
                marks.push('\n');
                code.push('\n');
            }
            let (_, text, mark) = look(line.kind);
            let color = |color: Hsla| HighlightStyle { color: Some(color), ..Default::default() };
            numbers.extend(line.new.or(line.old).map(|number| number.to_string()));
            let from = marks.len();
            marks.push_str(match line.kind {
                LineKind::Removed => "−",
                LineKind::Added => "+",
                LineKind::Context => " ",
            });
            mark_colors.push((from..marks.len(), color(mark)));
            let from = code.len();
            code.push_str(&line.text);
            if code.len() > from {
                code_colors.push((from..code.len(), color(text)));
            }
            match washes.last_mut() {
                Some((kind, count)) if *kind == line.kind => *count += 1,
                _ => washes.push((line.kind, 1)),
            }
        }
        let numbered = lines.iter().any(|line| line.new.or(line.old).is_some());
        let column = || div().flex_none().whitespace_nowrap().text_size(px(12.5)).line_height(px(LINE)).font_features(crate::tokens::fonts::numeric());
        div()
            .when(apart, |this| this.mt(px(6.0)).pt(px(6.0)).border_t_1().border_color(gpui::rgb(0x232326)))
            .when(!header.is_empty(), |this| this.child(column().px(px(12.0)).text_color(dim()).child(header.to_string())))
            .child(
                div()
                    .relative()
                    .flex()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .flex_col()
                            .children(washes.into_iter().map(|(kind, count)| div().flex_none().h(px(LINE * count as f32)).when_some(look(kind).0, |this, wash| this.bg(wash)))),
                    )
                    .when(numbered, |this| this.child(column().min_w(px(40.0)).pl(px(12.0)).text_right().text_color(gpui::rgb(0x5C5B60)).child(numbers)))
                    .child(column().w(px(26.0)).text_center().child(StyledText::new(SharedString::from(marks)).with_highlights(mark_colors)))
                    .child(column().pr(px(12.0)).child(selectable_text::text(&self.ch.select, format!("{key}-code"), StyledText::new(SharedString::from(code)).with_highlights(code_colors)))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_name_is_never_an_absolute_path() {
        let root = std::env::temp_dir().join("work");
        let inside = root.join("src").join("a.rs");
        assert_eq!(file_name(&inside.to_string_lossy(), Some(&root)), Path::new("src").join("a.rs").to_string_lossy());
        assert_eq!(file_name(&inside.to_string_lossy(), None), "a.rs", "no folder known");
        assert_eq!(file_name(&std::env::temp_dir().join("other").join("b.rs").to_string_lossy(), Some(&root)), "b.rs", "outside its folder");
        assert_eq!(file_name("src/a.rs", Some(&root)), "src/a.rs");
        assert_eq!(file_name("~/notes.md", None), "notes.md");
    }

    #[test]
    fn a_files_name_shows_what_doesnt_print_as_itself() {
        for (c, shown) in [('\u{202e}', "\\u{202e}"), ('\u{200b}', "\\u{200b}"), ('\u{2028}', "\\u{2028}")] {
            assert_eq!(file_name(&format!("src/a{c}.rs"), None), format!("src/a{shown}.rs"));
        }
    }
}
