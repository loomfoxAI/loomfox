//! Code mode's cached views: a terminal tab and the Files panel are drawn again only when they
//! change, not on every frame another part of the window asks for (a terminal printing in
//! another pane, say), and never left showing something stale.

use super::*;
use crate::shell::organisms::terminal_view::TerminalView;
use gpui::{Entity, TestAppContext, VisualTestContext};
use loomfox_term::{Feed, GridSize, Terminal};

/// A program in another process, fed by the test: no PTY thread to wake the test's executor.
struct Mute;

impl loomfox_term::Backend for Mute {
    fn input(&self, _: Vec<u8>) {}
    fn resize(&self, _: GridSize) {}
    fn kill(&self) {}
}

/// How many times views of `name` have been drawn so far.
fn drawn(name: &str) -> u64 {
    crate::render_stats::total(name)
}

/// Code mode on a code project's row with two terminal tabs side by side, and the row's folder:
/// the feed of the one on the left, then the feed of the one on the right (whose pane is focused).
fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Shell>, &mut VisualTestContext, PathBuf, Feed, Feed) {
    crate::render_stats::enable();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("loomfox");
    let company = root.join("globes/demo/companies/opn");
    std::fs::create_dir_all(&company).unwrap();
    std::fs::write(root.join("globes/demo/globe.toml"), "name = \"demo\"\n").unwrap();
    std::fs::write(company.join("company.toml"), "name = \"Opensource\"\nprefix = \"OPN\"\n").unwrap();
    let new = loomfox_core::project::NewProject {
        name: "forge".into(),
        kind: loomfox_core::project::ProjectKind::Code,
        source: loomfox_core::project::Source::Init,
        lead: None,
        trust_hooks: false,
    };
    loomfox_core::project::create_project(&company, &new, &mut |_| {}).unwrap();
    cx.update(crate::tokens::theme::init);
    let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(Some(root), "Menlo".into(), window, cx));
    let (left, left_feed) = Terminal::remote(std::sync::Arc::new(Mute), 1, "sh", GridSize::default());
    let (right, right_feed) = Terminal::remote(std::sync::Arc::new(Mute), 2, "sh", GridSize::default());
    let folder = shell.update_in(cx, |shell, window, cx| {
        shell.set_mode(CODE_MODE, window, cx);
        let folder = shell.rows().first().expect("the project's row").path.clone();
        shell.select_worktree(Some(folder.clone()), window, cx);
        for terminal in [left, right] {
            let view = cx.new(|cx| TerminalView::fed(terminal, cx));
            shell.add_terminal_tab(&folder, view, None, cx);
        }
        // The first tab into a pane of its own, on the right; the second stays on the left.
        shell.tab_sets.get_mut(&folder).unwrap().move_tab(0, 0, 0, crate::panes::Edge::Right, None);
        folder
    });
    cx.run_until_parked();
    (dir, shell, cx, folder, right_feed, left_feed)
}

/// Prints `line` in the terminal `feed` drives, and lets the view take it in.
fn print(feed: &mut Feed, line: &str, cx: &mut VisualTestContext) {
    feed.output(format!("{line}\r\n").as_bytes());
    cx.run_until_parked();
    // Output is taken in at most once per throttle step.
    cx.executor().advance_clock(std::time::Duration::from_millis(50));
    cx.run_until_parked();
}

#[gpui::test]
fn a_printing_terminal_draws_itself_again_and_not_the_other_pane_or_files(cx: &mut TestAppContext) {
    let (_dir, _shell, cx, _folder, mut printing, _idle) = open(cx);
    assert!(drawn("FilesPanel") > 0, "Files shows beside the terminals");
    let (terminals, files) = (drawn("TerminalView"), drawn("FilesPanel"));
    for n in 0..5 {
        print(&mut printing, &format!("line {n}"), cx);
    }
    assert_eq!(drawn("TerminalView") - terminals, 5, "the printing terminal, once per output, and not the idle one");
    assert_eq!(drawn("FilesPanel"), files, "Files didn't change");
}

#[gpui::test]
fn output_in_a_tab_behind_another_draws_nothing(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing, mut behind) = open(cx);
    // A third tab, in front of the idle one's in the focused pane: that one is behind it now.
    let (front, _front_feed) = Terminal::remote(std::sync::Arc::new(Mute), 3, "sh", GridSize::default());
    shell.update_in(cx, |shell, _, cx| {
        let view = cx.new(|cx| TerminalView::fed(front, cx));
        shell.add_terminal_tab(&folder, view, None, cx);
    });
    cx.run_until_parked();
    // Its first output can change its status, which the tab strip shows.
    print(&mut behind, "first", cx);
    let frames = drawn("Shell");
    print(&mut behind, "nobody sees this", cx);
    assert_eq!(drawn("Shell"), frames, "no frame for a tab nobody sees");
}

/// Files follows the Shell's row, which it learns of while the Shell draws (here its folder
/// went away): Files is drawn afresh in that same frame rather than from its cache.
#[gpui::test]
fn files_follows_the_row_in_the_same_frame(cx: &mut TestAppContext) {
    let (dir, shell, cx, folder, _printing, _idle) = open(cx);
    let files = drawn("FilesPanel");
    std::fs::rename(&folder, dir.path().join("moved")).unwrap();
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(drawn("FilesPanel") - files, 1, "Files drawn without the row's folder");
}

/// A zoom changes text sizes, not always a pane's bounds: the cached terminals are drawn again
/// even when nothing else about them changed.
#[gpui::test]
fn zooming_draws_the_cached_terminals_again(cx: &mut TestAppContext) {
    let (_dir, shell, cx, _folder, _printing, _idle) = open(cx);
    let terminals = drawn("TerminalView");
    // The zoom saved as it was: only the refresh can draw them.
    shell.update_in(cx, |shell, window, cx| shell.zoom_to(|_| {}, window, cx));
    cx.run_until_parked();
    assert_eq!(drawn("TerminalView") - terminals, 2, "both panes");
}

/// Cached, Files is laid out on its own in its bounds: it still fills them.
#[gpui::test]
fn cached_files_fills_its_place(cx: &mut TestAppContext) {
    let (_dir, shell, cx, _folder, _printing, _idle) = open(cx);
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let slot = cx.debug_bounds("files-slot").expect("the place for Files");
    let files = cx.debug_bounds("files-panel").expect("Files");
    assert_eq!(files.size, slot.size);
}
