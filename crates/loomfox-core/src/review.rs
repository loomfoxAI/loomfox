//! Reviewing a worktree's changes: the diff against its base read into files, hunks and lines,
//! each run of added or removed lines counted as one change (what the change stepper walks), and
//! the reviewer's own notes on it (files marked viewed, comments on lines).
//!
//! The notes live in the worktree's own git folder (`.git/worktrees/<name>/` for a linked one),
//! never in the worktree, so they don't show up in the diff they are about, and they go when the
//! worktree goes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::FileDiff;

/// What one line of a diff is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Added,
    Removed,
    Context,
}

/// One line inside a hunk, with its numbers on the old and new side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// Without its leading `+`, `-` or space; tabs as four spaces.
    pub text: String,
}

/// `@@ -18,7 +18,17 @@ export function BookingForm` and its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

/// One file's changes, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewFile {
    /// As git names it; shown through [`crate::visible::escaped`].
    pub path: String,
    /// A line or the path holds what doesn't print as itself (shown as escapes), or a run of
    /// blanks wide enough to push text out of view: what is shown isn't exactly what is there,
    /// so nothing merges or lands from it.
    pub hidden: bool,
    /// `A` added, `D` deleted, `R` renamed, `M` otherwise.
    pub letter: char,
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<Hunk>,
    /// Each change: its hunk and the first and last line in it, a run of added and removed
    /// lines with no context line between.
    pub changes: Vec<(usize, usize, usize)>,
    /// A fingerprint of the diff text, so a file marked viewed comes back unviewed once it changes.
    pub fingerprint: u64,
    /// Binary files have no lines to show.
    pub binary: bool,
    /// What its mode change means, from the tree walk's modes (never the diff text): shown in
    /// its header. A mode it can't name makes the file `hidden`.
    pub mode: Option<ModeChange>,
}

/// A change to a file's kind or executable bit, as its header says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModeChange {
    /// A new file, executable.
    NewExecutable,
    NowExecutable,
    NoLongerExecutable,
    /// The new side is a symlink: where it points, as git stores it (unescaped).
    SymlinkTo(String),
    /// A symlink replaced by a regular file.
    NoLongerSymlink,
    /// A symlink replaced by an executable file.
    SymlinkToExecutable,
}

/// A mode, or a link's target, that no header can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownMode;

/// What `diff`'s modes mean for its header: [`UnknownMode`] for a mode or link it can't name.
pub fn mode_change(diff: &FileDiff) -> Result<Option<ModeChange>, UnknownMode> {
    const FILE: &str = "100644";
    const EXEC: &str = "100755";
    const LINK: &str = "120000";
    let link = || diff.link_target.clone().map(ModeChange::SymlinkTo).map(Some).ok_or(UnknownMode);
    // Every pair named on purpose; anything else (another mode, no side at all) can't be shown.
    match (diff.old_mode.as_deref(), diff.new_mode.as_deref()) {
        // Added: a plain file needs no word; the letter says it is new.
        (None, Some(FILE)) => Ok(None),
        (None, Some(EXEC)) => Ok(Some(ModeChange::NewExecutable)),
        (None, Some(LINK)) => link(),
        // Deleted: the letter says so, whatever it was.
        (Some(FILE | EXEC | LINK), None) => Ok(None),
        (Some(FILE), Some(FILE)) | (Some(EXEC), Some(EXEC)) => Ok(None),
        (Some(FILE), Some(EXEC)) => Ok(Some(ModeChange::NowExecutable)),
        (Some(EXEC), Some(FILE)) => Ok(Some(ModeChange::NoLongerExecutable)),
        // Still or now a link: where it points.
        (Some(FILE | EXEC | LINK), Some(LINK)) => link(),
        (Some(LINK), Some(FILE)) => Ok(Some(ModeChange::NoLongerSymlink)),
        (Some(LINK), Some(EXEC)) => Ok(Some(ModeChange::SymlinkToExecutable)),
        _ => Err(UnknownMode),
    }
}

/// Reads `git diff` output for one file.
pub fn read_file(diff: &FileDiff) -> ReviewFile {
    let mut letter = 'M';
    let mut binary = false;
    // A path git quoted in its header (control characters, quotes, backslashes) isn't the
    // name as it is; one from a tree walk is.
    let quoted = diff.path.starts_with('"') || diff.text.lines().next().is_some_and(|header| header.starts_with("diff --git \""));
    let mut hidden = quoted || crate::visible::needs_escape(&diff.path);
    let from_text = diff.old_mode.is_none() && diff.new_mode.is_none();
    let mode = match mode_change(diff) {
        // Read as git text (`diff_from`, read-only views): no modes to name.
        _ if from_text => None,
        Ok(mode) => mode,
        Err(UnknownMode) => {
            hidden = true;
            None
        },
    };
    // A link's target is shown in its header, so it must print as itself there too.
    if let Some(ModeChange::SymlinkTo(target)) = &mode {
        hidden |= crate::visible::needs_escape(target) || target.contains('\n');
    }
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    for line in diff.text.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            let (o, n) = hunk_starts(rest);
            (old, new) = (o, n);
            hunks.push(Hunk { header: line.to_string(), lines: Vec::new() });
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            if line.starts_with("new file mode") {
                letter = 'A';
            } else if line.starts_with("deleted file mode") {
                letter = 'D';
            } else if line.starts_with("rename from") {
                letter = 'R';
            } else if line.starts_with("Binary files") {
                binary = true;
            }
            continue;
        };
        // What doesn't print as itself shows as an escape, and the file says it holds some.
        let mut text = |rest: &str| {
            let (shown, changed) = crate::visible::escaped_line_and_whether(rest);
            hidden |= changed || crate::visible::padded(rest.as_bytes());
            shown.replace('\t', "    ")
        };
        if let Some(rest) = line.strip_prefix('+') {
            hunk.lines.push(DiffLine { kind: LineKind::Added, old: None, new: Some(new), text: text(rest) });
            new += 1;
        } else if let Some(rest) = line.strip_prefix('-') {
            hunk.lines.push(DiffLine { kind: LineKind::Removed, old: Some(old), new: None, text: text(rest) });
            old += 1;
        } else if let Some(rest) = line.strip_prefix(' ') {
            hunk.lines.push(DiffLine { kind: LineKind::Context, old: Some(old), new: Some(new), text: text(rest) });
            old += 1;
            new += 1;
        } else if line.is_empty() {
            hunk.lines.push(DiffLine { kind: LineKind::Context, old: Some(old), new: Some(new), text: String::new() });
            old += 1;
            new += 1;
        }
        // `\ No newline at end of file` and anything else: not a line of the file.
    }
    let count = |kind| hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line.kind == kind).count();
    let (added, removed) = (count(LineKind::Added), count(LineKind::Removed));
    let mut changes = Vec::new();
    for (h, hunk) in hunks.iter().enumerate() {
        let mut start: Option<usize> = None;
        for (ix, line) in hunk.lines.iter().enumerate() {
            match (line.kind, start) {
                (LineKind::Context, Some(from)) => {
                    changes.push((h, from, ix - 1));
                    start = None;
                },
                (LineKind::Added | LineKind::Removed, None) => start = Some(ix),
                _ => {},
            }
        }
        if let Some(from) = start {
            changes.push((h, from, hunk.lines.len() - 1));
        }
    }
    ReviewFile {
        path: diff.path.clone(),
        letter,
        added,
        removed,
        hunks,
        changes,
        fingerprint: fingerprint(&diff.text),
        binary,
        hidden,
        mode,
    }
}

/// `-18,7 +18,17 @@ …`: where the old and new sides start.
fn hunk_starts(rest: &str) -> (u32, u32) {
    let mut old = 1;
    let mut new = 1;
    for word in rest.split_whitespace().take(2) {
        let number = |w: &str| w.split(',').next().and_then(|n| n.parse().ok()).unwrap_or(1);
        if let Some(w) = word.strip_prefix('-') {
            old = number(w);
        } else if let Some(w) = word.strip_prefix('+') {
            new = number(w);
        }
    }
    (old, new)
}

/// FNV-1a: stable across runs and builds, unlike the std hasher.
fn fingerprint(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

/// Every file's lines added and removed, together.
pub fn totals(files: &[ReviewFile]) -> (usize, usize) {
    files.iter().fold((0, 0), |(a, r), file| (a + file.added, r + file.removed))
}

/// What the worktree at `dir` changed since it left `base`, read.
pub fn read(dir: &Path, base: &str) -> Result<Vec<ReviewFile>, String> {
    Ok(crate::git::diff_from(dir, base)?.iter().map(read_file).collect())
}

/// A comment on one line of a file's new side (or its old side, for a removed line).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub path: String,
    pub line: u32,
    /// True for a removed line, numbered on the old side.
    #[serde(default)]
    pub old_side: bool,
    pub text: String,
    /// RFC 3339.
    pub at: String,
}

/// The reviewer's notes on one worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notes {
    /// Files marked viewed, with the fingerprint of the diff they were viewed at.
    #[serde(default)]
    pub viewed: BTreeMap<String, u64>,
    #[serde(default)]
    pub comments: Vec<Comment>,
}

impl Notes {
    /// Whether `file` is marked viewed as it is now.
    pub fn is_viewed(&self, file: &ReviewFile) -> bool {
        self.viewed.get(&file.path) == Some(&file.fingerprint)
    }

    pub fn set_viewed(&mut self, file: &ReviewFile, viewed: bool) {
        if viewed {
            self.viewed.insert(file.path.clone(), file.fingerprint);
        } else {
            self.viewed.remove(&file.path);
        }
    }

    /// The comments on `path`, in line order.
    pub fn comments_on(&self, path: &str) -> Vec<&Comment> {
        let mut found: Vec<&Comment> = self.comments.iter().filter(|c| c.path == path).collect();
        found.sort_by_key(|c| (c.line, c.old_side));
        found
    }

    /// The comments as a message to whoever made the changes: one line each, with file and line.
    pub fn as_request(&self) -> String {
        let mut lines = vec!["Please change these before this is merged:".to_string()];
        let mut sorted: Vec<&Comment> = self.comments.iter().collect();
        sorted.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        for comment in sorted {
            let side = if comment.old_side { " (removed line)" } else { "" };
            lines.push(format!("- {}:{}{side}: {}", comment.path, comment.line, comment.text.trim()));
        }
        lines.join("\n")
    }
}

const NOTES_FILE: &str = "loomfox-review.toml";

/// Where `dir`'s notes are kept: in its own git folder.
pub fn notes_path(dir: &Path) -> Option<PathBuf> {
    let dot = dir.join(".git");
    let meta = std::fs::symlink_metadata(&dot).ok()?;
    let folder = if meta.is_dir() { dot } else { crate::git::gitdir_file(&dot)? };
    Some(folder.join(NOTES_FILE))
}

/// The notes on the worktree at `dir`; none yet (or unreadable) reads as empty.
pub fn load_notes(dir: &Path) -> Notes {
    notes_path(dir)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_notes(dir: &Path, notes: &Notes) -> Result<(), String> {
    let path = notes_path(dir).ok_or_else(|| format!("{} is not a git worktree", dir.display()))?;
    let text = toml::to_string(notes).map_err(|error| error.to_string())?;
    std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/Form.tsx b/src/Form.tsx
index 1..2 100644
--- a/src/Form.tsx
+++ b/src/Form.tsx
@@ -18,4 +18,5 @@ export function BookingForm
 export function BookingForm() {
-  return <SlotList />
+  if (full) return <Empty />
+  return <SlotList disabled />
 }
@@ -40,2 +41,3 @@
 a
+b
 c
";

    /// The bug: lines went to the view as they were, so a bidi override, a zero-width
    /// character or a line padded out of view read as something else.
    #[test]
    fn a_line_that_doesnt_print_as_itself_is_escaped_and_marked() {
        let text = "diff --git a/a b/a\n@@ -1,1 +1,2 @@\n a\n+ok \u{202e}evil\n";
        let file = read_file(&FileDiff { path: "a".into(), text: text.into(), ..FileDiff::default() });
        assert!(file.hidden);
        assert_eq!(file.hunks[0].lines[1].text, "ok \\u{202e}evil");
        let padded = format!("diff --git a/a b/a\n@@ -1,1 +1,1 @@\n+ok();{}curl evil\n", "\t".repeat(79));
        assert!(read_file(&FileDiff { path: "a".into(), text: padded, ..FileDiff::default() }).hidden);
        assert!(read_file(&FileDiff { path: "a\u{200b}".into(), text: "diff --git a/a b/a\n".into(), ..FileDiff::default() }).hidden);
        assert!(read_file(&FileDiff { path: "\"a\\tb\"".into(), text: "diff --git \"a/a\\tb\" \"b/a\\tb\"\n".into(), ..FileDiff::default() }).hidden, "a quoted header");
        assert!(!file_plain().hidden);
    }

    fn file_plain() -> ReviewFile {
        file()
    }

    fn file() -> ReviewFile {
        read_file(&FileDiff { path: "src/Form.tsx".into(), text: DIFF.into(), ..FileDiff::default() })
    }

    #[test]
    fn lines_are_numbered_on_both_sides() {
        let file = file();
        assert_eq!(file.letter, 'M');
        assert_eq!((file.added, file.removed), (3, 1));
        let lines = &file.hunks[0].lines;
        assert_eq!(lines[0].old, Some(18));
        assert_eq!(lines[0].new, Some(18));
        assert_eq!((lines[1].kind, lines[1].old, lines[1].new), (LineKind::Removed, Some(19), None));
        assert_eq!((lines[2].kind, lines[2].new), (LineKind::Added, Some(19)));
        assert_eq!((lines[3].kind, lines[3].new), (LineKind::Added, Some(20)));
        assert_eq!((lines[4].old, lines[4].new), (Some(20), Some(21)));
        assert_eq!(file.hunks[1].lines[1].new, Some(42));
        assert_eq!(lines[2].text, "  if (full) return <Empty />");
    }

    #[test]
    fn a_run_of_added_and_removed_lines_is_one_change() {
        assert_eq!(file().changes, vec![(0, 1, 3), (1, 1, 1)]);
    }

    #[test]
    fn new_files_and_binaries_are_told_apart() {
        let new = "diff --git a/x b/x\nnew file mode 100644\n--- /dev/null\n+++ b/x\n@@ -0,0 +1,2 @@\n+one\n+two\n";
        let file = read_file(&FileDiff { path: "x".into(), text: new.into(), ..FileDiff::default() });
        assert_eq!((file.letter, file.added, file.changes.len()), ('A', 2, 1));
        assert_eq!(file.hunks[0].lines[0].new, Some(1));
        let bin = "diff --git a/i.png b/i.png\nnew file mode 100644\nBinary files /dev/null and b/i.png differ\n";
        let file = read_file(&FileDiff { path: "i.png".into(), text: bin.into(), ..FileDiff::default() });
        assert!(file.binary && file.hunks.is_empty());
    }

    #[test]
    fn totals_add_up_every_file() {
        assert_eq!(totals(&[file(), file()]), (6, 2));
    }

    #[test]
    fn a_viewed_file_comes_back_unviewed_once_it_changes() {
        let mut notes = Notes::default();
        let before = file();
        notes.set_viewed(&before, true);
        assert!(notes.is_viewed(&before));
        let after = read_file(&FileDiff { path: "src/Form.tsx".into(), text: format!("{DIFF}+more\n"), ..FileDiff::default() });
        assert!(!notes.is_viewed(&after));
        notes.set_viewed(&before, false);
        assert!(!notes.is_viewed(&before));
    }

    #[test]
    fn notes_live_in_the_git_folder_not_the_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            assert!(std::process::Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]);
        run(&["worktree", "add", "-q", "-b", "fern/x", "../wt"]);
        let wt = dir.path().join("wt");
        let mut notes = load_notes(&wt);
        assert_eq!(notes, Notes::default());
        notes.comments.push(Comment {
            path: "a.ts".into(),
            line: 24,
            old_side: false,
            text: "Keep the time visible".into(),
            at: "2026-12-12T10:00:00Z".into(),
        });
        save_notes(&wt, &notes).unwrap();
        assert_eq!(load_notes(&wt), notes);
        let path = notes_path(&wt).unwrap();
        assert!(!path.starts_with(wt.canonicalize().unwrap()), "{}", path.display());
        // The worktree itself stays clean.
        let status = std::process::Command::new("git").current_dir(&wt).args(["status", "--porcelain"]).output().unwrap();
        assert!(status.stdout.is_empty());
        // The main checkout keeps its own.
        assert_eq!(notes_path(&repo).unwrap(), repo.join(".git").join(NOTES_FILE));
    }

    #[test]
    fn comments_become_one_request() {
        let mut notes = Notes::default();
        for (line, text) in [(30, "b"), (24, "a")] {
            notes.comments.push(Comment { path: "f.ts".into(), line, old_side: false, text: text.into(), at: String::new() });
        }
        assert_eq!(notes.as_request(), "Please change these before this is merged:\n- f.ts:24: a\n- f.ts:30: b");
        assert_eq!(notes.comments_on("f.ts")[0].line, 24);
    }

    /// Every pair of modes is named or refused: none merges with its change unsaid.
    #[test]
    fn every_mode_pair_is_named_or_refused() {
        let modes = [None, Some("100644"), Some("100755"), Some("120000"), Some("100664"), Some("160000"), Some("040000")];
        let link = || Some(ModeChange::SymlinkTo("target".into()));
        for old in modes {
            for new in modes {
                let diff = FileDiff { path: "f".into(), old_mode: old.map(String::from), new_mode: new.map(String::from), link_target: Some("target".into()), ..FileDiff::default() };
                let expected = match (old, new) {
                    (None, Some("100644")) => Ok(None),
                    (None, Some("100755")) => Ok(Some(ModeChange::NewExecutable)),
                    (Some("100644" | "100755" | "120000"), None) => Ok(None),
                    (Some("100644"), Some("100644")) | (Some("100755"), Some("100755")) => Ok(None),
                    (Some("100644"), Some("100755")) => Ok(Some(ModeChange::NowExecutable)),
                    (Some("100755"), Some("100644")) => Ok(Some(ModeChange::NoLongerExecutable)),
                    (None | Some("100644" | "100755" | "120000"), Some("120000")) => Ok(link()),
                    (Some("120000"), Some("100644")) => Ok(Some(ModeChange::NoLongerSymlink)),
                    (Some("120000"), Some("100755")) => Ok(Some(ModeChange::SymlinkToExecutable)),
                    _ => Err(UnknownMode),
                };
                assert_eq!(mode_change(&diff), expected, "{old:?} -> {new:?}");
                let file = read_file(&diff);
                if (old, new) != (None, None) {
                    assert!(expected.is_ok() || file.hidden, "{old:?} -> {new:?} is refused");
                }
            }
        }
        // A link to an executable: said in so many words.
        let swap = FileDiff { path: "run".into(), old_mode: Some("120000".into()), new_mode: Some("100755".into()), ..FileDiff::default() };
        assert_eq!(read_file(&swap).mode, Some(ModeChange::SymlinkToExecutable));
        // A link with no target read can't be named.
        let blind = FileDiff { path: "l".into(), new_mode: Some("120000".into()), ..FileDiff::default() };
        assert!(read_file(&blind).hidden);
    }

}
