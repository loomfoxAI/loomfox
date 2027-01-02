//! Code mode's cached views: terminal, file, Markdown, diff, Browser and Mobile tabs and the
//! Files panel are drawn again only when they change, not on every frame another part of the window asks for (a
//! terminal printing in another pane, say), and never left showing something stale.

use super::*;
use crate::shell::organisms::diff_view::{DiffView, Mode as DiffMode};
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
    // Draws are counted: only the reloads a test makes may draw.
    crate::shell::live::no_watcher_on_this_thread();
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

/// Code mode with a printing terminal tab, and a file, a Markdown and a diff tab each in a pane
/// of its own beside it (the terminal's pane focused): the terminal's feed and the row's folder.
fn open_views(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Shell>, &mut VisualTestContext, PathBuf, Feed) {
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
    let (terminal, feed) = Terminal::remote(std::sync::Arc::new(Mute), 1, "sh", GridSize::default());
    let folder = shell.update_in(cx, |shell, window, cx| {
        shell.set_mode(CODE_MODE, window, cx);
        let folder = shell.rows().first().expect("the project's row").path.clone();
        shell.select_worktree(Some(folder.clone()), window, cx);
        folder
    });
    let text: String = (0..200).map(|n| format!("let line_{n} = {n};\n")).collect();
    std::fs::write(folder.join("main.rs"), &text).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&folder)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["add", "main.rs"]);
    git(&["commit", "-qm", "main"]);
    std::fs::write(folder.join("main.rs"), text.replace("line_5 =", "changed_5 =")).unwrap();
    std::fs::write(folder.join("notes.md"), "# Notes\n\nSee [the list](todo.md) and [the web](https://example.com).\n").unwrap();
    shell.update_in(cx, |shell, window, cx| {
        let view = cx.new(|cx| TerminalView::fed(terminal, cx));
        shell.add_terminal_tab(&folder, view, None, cx);
        shell.open_file(folder.join("main.rs"), window, cx);
        shell.open_file(folder.join("notes.md"), window, cx);
        let files = loomfox_core::review::read(&folder, "HEAD").unwrap();
        assert!(!files.is_empty());
        let mono = shell.mono.clone();
        let diff = cx.new(|cx| DiffView::for_worktree(DiffMode::Tab, folder.clone(), "HEAD".into(), files, true, None, mono, cx));
        shell.open_view_tab(Tab::Diff(diff), window, cx);
        // Each view tab into a pane of its own; the terminal stays in the first.
        let set = shell.tab_sets.get_mut(&folder).unwrap();
        for edge in [crate::panes::Edge::Right, crate::panes::Edge::Bottom, crate::panes::Edge::Bottom] {
            assert!(set.move_tab(0, 1, 0, edge, None));
        }
        set.focused = 0;
        cx.notify();
    });
    settle(&shell, cx);
    (dir, shell, cx, folder, feed)
}

/// Lets everything opened land, then draws the Shell twice: a tab drawn afresh in one frame is
/// cached again from the next.
fn settle(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    for _ in 0..2 {
        shell.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    }
}

/// Whether a tab is of one kind.
type TabKind = fn(&Tab) -> bool;

/// The pane each kind of view tab is in.
fn pane_of(shell: &Entity<Shell>, folder: &Path, kind: TabKind, cx: &mut VisualTestContext) -> crate::panes::PaneId {
    shell.read_with(cx, |shell, _| {
        let set = &shell.tab_sets[folder];
        *set.panes.iter().find(|(_, pane)| pane.active_tab().is_some_and(|tab| kind(&tab.tab))).expect("a pane showing it").0
    })
}

#[gpui::test]
fn file_markdown_and_diff_tabs_draw_nothing_while_a_terminal_prints(cx: &mut TestAppContext) {
    let (_dir, _shell, cx, _folder, mut printing) = open_views(cx);
    let views = ["FileViewer", "MarkdownView", "DiffView"];
    let before: Vec<u64> = views.iter().map(|view| drawn(view)).collect();
    assert!(before.iter().all(|count| *count > 0), "all three show");
    let terminals = drawn("TerminalView");
    for n in 0..5 {
        print(&mut printing, &format!("line {n}"), cx);
    }
    assert_eq!(drawn("TerminalView") - terminals, 5);
    for (view, before) in views.iter().zip(before) {
        assert_eq!(drawn(view), before, "{view} didn't change");
    }
}

/// Cached, each view tab is laid out on its own in its bounds: it still fills them.
#[gpui::test]
fn cached_view_tabs_fill_their_place(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing) = open_views(cx);
    let kinds: [(&str, TabKind); 3] = [
        ("file-viewer", |tab| matches!(tab, Tab::Viewer(_))),
        ("markdown-view", |tab| matches!(tab, Tab::Markdown(_))),
        ("diff-view", |tab| matches!(tab, Tab::Diff(_))),
    ];
    for (selector, kind) in kinds {
        let pane = pane_of(&shell, &folder, kind, cx);
        let slot = cx.debug_bounds(Box::leak(format!("tab-body-{pane}").into_boxed_str())).expect("the tab's place");
        let view = cx.debug_bounds(selector).expect("the tab");
        assert_eq!(view.size, slot.size, "{selector}");
    }
}

/// A file tab's git letter comes from the Shell, which hands it over while it draws: the tab is
/// drawn afresh in that same frame, and cached again once nothing changed.
#[gpui::test]
fn a_file_tabs_git_letter_shows_in_the_same_frame(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing) = open_views(cx);
    let files = drawn("FileViewer");
    shell.update(cx, |shell, cx| {
        let path = folder.join("main.rs");
        let letter = if shell.file_status.get(&path) == Some(&'D') { 'A' } else { 'D' };
        shell.file_status.insert(path, letter);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(drawn("FileViewer") - files, 1, "drawn with its new letter");
    settle(&shell, cx);
    let files = drawn("FileViewer");
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(drawn("FileViewer"), files, "nothing changed");
}

/// A relative link is live only while its file is there, which nothing notifies: the tab is
/// drawn again when the Shell's refresh finds the link changed, and not when it didn't.
#[gpui::test]
fn a_markdown_link_follows_its_file_coming_and_going(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing) = open_views(cx);
    shell.update(cx, |shell, cx| shell.refresh(cx));
    settle(&shell, cx);
    let markdown = drawn("MarkdownView");
    std::fs::write(folder.join("todo.md"), "- one\n").unwrap();
    shell.update(cx, |shell, cx| shell.refresh(cx));
    cx.run_until_parked();
    assert_eq!(drawn("MarkdownView") - markdown, 1, "the link opens the new file");
    settle(&shell, cx);
    let markdown = drawn("MarkdownView");
    shell.update(cx, |shell, cx| shell.refresh(cx));
    cx.run_until_parked();
    assert_eq!(drawn("MarkdownView"), markdown, "no link changed");
}

/// The image is placed from its surface's size, known only once drawn: when its pane changes
/// size, the cached tab is drawn again with the new size once that frame is done.
#[gpui::test]
fn a_resized_image_is_placed_again(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing, _idle) = open(cx);
    let png = folder.join("logo.png");
    image::RgbImage::from_pixel(64, 48, image::Rgb([255, 136, 0])).save(&png).unwrap();
    shell.update_in(cx, |shell, window, cx| shell.open_file(png, window, cx));
    settle(&shell, cx);
    let centred = |cx: &mut VisualTestContext| {
        let surface = cx.debug_bounds("viewer-surface").expect("the surface");
        let image = cx.debug_bounds("viewer-image").expect("the image");
        let gap = image.center() - surface.center();
        f32::from(gap.x).abs() < 1.0 && f32::from(gap.y).abs() < 1.0
    };
    assert!(centred(cx), "fitted in the middle");
    shell.update(cx, |shell, cx| {
        shell.tab_sets.get_mut(&folder).unwrap().set_ratio(&[], 0.3);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(centred(cx), "fitted in the middle of its new place");
}

/// A Markdown tab behind another isn't drawn, so its links stay as last found: once a linked
/// file appears, quiet refreshes after the first don't draw the window for it again.
#[gpui::test]
fn a_hidden_markdown_tab_asks_for_one_frame_when_a_link_changes(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing, _idle) = open(cx);
    std::fs::write(folder.join("notes.md"), "See [the list](todo.md).\n").unwrap();
    std::fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
    shell.update_in(cx, |shell, window, cx| {
        shell.open_file(folder.join("notes.md"), window, cx);
        shell.open_file(folder.join("main.rs"), window, cx);
    });
    settle(&shell, cx);
    std::fs::write(folder.join("todo.md"), "- one\n").unwrap();
    shell.update(cx, |shell, cx| shell.refresh_quiet(cx));
    settle(&shell, cx);
    let frames = drawn("Shell");
    shell.update(cx, |shell, cx| shell.refresh_quiet(cx));
    cx.run_until_parked();
    assert_eq!(drawn("Shell"), frames, "nothing changed since");
}

/// A plain screen picture `shade` of grey, as the simulator sends it.
fn screen_png(shade: u8) -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(39, 85, image::Rgba([shade, shade, shade, 0xff]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

/// Code mode with a printing terminal tab, and a Browser tab on a page and a Mobile tab on a
/// running device each in a pane of its own beside it (the terminal's pane focused): the
/// terminal's feed, the row's folder, and the two views.
#[allow(clippy::type_complexity)]
fn open_web(
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Shell>, &mut VisualTestContext, PathBuf, Feed, Entity<BrowserView>, Entity<SimulatorView>) {
    use loomfox_core::simulator::{Device, Fake, Screen};
    crate::render_stats::enable();
    // Draws are counted: only the reloads a test makes may draw.
    crate::shell::live::no_watcher_on_this_thread();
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
    let (terminal, feed) = Terminal::remote(std::sync::Arc::new(Mute), 1, "sh", GridSize::default());
    let device = Device { udid: "A".into(), name: "iPhone 16 Pro".into(), runtime: "iOS 18.6".into(), booted: true };
    let backend: std::sync::Arc<dyn loomfox_core::simulator::Backend> = std::sync::Arc::new(Fake {
        devices: vec![device.clone()],
        screen: Some(Screen { width: 393.0, height: 852.0, scale: 1.0 }),
        frame: Some(screen_png(0xf0)),
        ..Fake::default()
    });
    let (folder, browser, simulator) = shell.update_in(cx, |shell, window, cx| {
        shell.set_mode(CODE_MODE, window, cx);
        let folder = shell.rows().first().expect("the project's row").path.clone();
        shell.select_worktree(Some(folder.clone()), window, cx);
        let view = cx.new(|cx| TerminalView::fed(terminal, cx));
        shell.add_terminal_tab(&folder, view, None, cx);
        let browser = cx.new(|cx| BrowserView::new(Some("https://example.com/".into()), window, cx));
        shell.open_view_tab(Tab::Browser(browser.clone()), window, cx);
        let simulator = cx.new(|cx| SimulatorView::with_backend(Default::default(), Some(backend), window, cx));
        shell.open_view_tab(Tab::Simulator(simulator.clone()), window, cx);
        let set = shell.tab_sets.get_mut(&folder).unwrap();
        for edge in [crate::panes::Edge::Right, crate::panes::Edge::Bottom] {
            assert!(set.move_tab(0, 1, 0, edge, None));
        }
        set.focused = 0;
        cx.notify();
        (folder, browser, simulator)
    });
    cx.run_until_parked();
    simulator.update(cx, |view, cx| view.choose(device, cx));
    cx.run_until_parked();
    settle(&shell, cx);
    // The page's first news (here, that it can't be embedded) comes on the next poll.
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    settle(&shell, cx);
    (dir, shell, cx, folder, feed, browser, simulator)
}

#[gpui::test]
fn browser_and_mobile_tabs_draw_nothing_while_a_terminal_prints(cx: &mut TestAppContext) {
    let (_dir, _shell, cx, _folder, mut printing, _browser, _simulator) = open_web(cx);
    let (browsers, simulators) = (drawn("BrowserView"), drawn("SimulatorView"));
    assert!(browsers > 0 && simulators > 0, "both show");
    let terminals = drawn("TerminalView");
    for n in 0..20 {
        print(&mut printing, &format!("line {n}"), cx);
    }
    eprintln!(
        "renders over 20 lines: TerminalView={} BrowserView={} SimulatorView={}",
        drawn("TerminalView") - terminals,
        drawn("BrowserView") - browsers,
        drawn("SimulatorView") - simulators
    );
    assert_eq!(drawn("TerminalView") - terminals, 20);
    assert_eq!(drawn("BrowserView"), browsers, "the Browser tab didn't change");
    assert_eq!(drawn("SimulatorView"), simulators, "the Mobile tab didn't change");
}

/// Cached, the Browser and Mobile tabs are laid out on their own in their bounds: they still
/// fill them (the native page is placed in the Browser tab's).
#[gpui::test]
fn cached_browser_and_mobile_tabs_fill_their_place(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing, _browser, _simulator) = open_web(cx);
    let kinds: [(&str, TabKind); 2] =
        [("browser-view", |tab| matches!(tab, Tab::Browser(_))), ("simulator-view", |tab| matches!(tab, Tab::Simulator(_)))];
    for (selector, kind) in kinds {
        let pane = pane_of(&shell, &folder, kind, cx);
        let slot = cx.debug_bounds(Box::leak(format!("tab-body-{pane}").into_boxed_str())).expect("the tab's place");
        let view = cx.debug_bounds(selector).expect("the tab");
        assert_eq!(view.size, slot.size, "{selector}");
    }
}

/// The frames a Browser tab's page has been placed in so far.
fn placed() -> Vec<Bounds<Pixels>> {
    crate::shell::organisms::browser::PLACED.with_borrow(Clone::clone)
}

/// A menu or dialog hides the native page; the Shell lets it show again while it draws, too
/// late for a notify: the tab is drawn afresh in that frame, which places the page again.
#[gpui::test]
fn a_browser_page_shows_again_when_a_menu_closes(cx: &mut TestAppContext) {
    let (_dir, shell, cx, _folder, _printing, browser, _simulator) = open_web(cx);
    browser.read_with(cx, |browser, _| browser.set_suppressed(true));
    let before = placed().len();
    let browsers = drawn("BrowserView");
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(!browser.read_with(cx, |browser, _| browser.is_suppressed()));
    assert_eq!(drawn("BrowserView") - browsers, 1, "drawn afresh");
    assert!(placed().len() > before, "the page placed again, so it shows");
    settle(&shell, cx);
    let browsers = drawn("BrowserView");
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(drawn("BrowserView"), browsers, "cached again once nothing changed");
}

/// The native page follows its pane when the pane changes size.
#[gpui::test]
fn a_resized_browser_tab_places_its_page_again(cx: &mut TestAppContext) {
    let (_dir, shell, cx, folder, _printing, _browser, _simulator) = open_web(cx);
    let was = *placed().last().expect("placed");
    shell.update(cx, |shell, cx| {
        shell.tab_sets.get_mut(&folder).unwrap().set_ratio(&[], 0.3);
        cx.notify();
    });
    cx.run_until_parked();
    let now = *placed().last().expect("placed");
    assert_ne!(now, was, "placed in its new bounds");
    let view = cx.debug_bounds("browser-view").expect("the tab");
    assert_eq!(now.size.width, view.size.width, "as wide as the tab");
}

/// Code mode's chrome (and the driving company's name in it) is handed over while the Shell
/// draws: the tab is drawn with it in that same frame.
#[gpui::test]
fn a_browser_tabs_chrome_shows_in_the_same_frame(cx: &mut TestAppContext) {
    let (_dir, shell, cx, _folder, _printing, browser, _simulator) = open_web(cx);
    browser.read_with(cx, |browser, _| browser.set_code_chrome(Some("Elsewhere".into())));
    let browsers = drawn("BrowserView");
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(drawn("BrowserView") - browsers, 1, "drawn with Code mode's chrome back");
}

/// A page that can't be embedded is found out while painting: the message shows.
#[gpui::test]
fn a_browser_tabs_embed_failure_shows(cx: &mut TestAppContext) {
    let (_dir, _shell, cx, _folder, _printing, browser, _simulator) = open_web(cx);
    assert!(browser.read_with(cx, |browser, _| browser.embed_error()).is_some(), "tests have no native window");
    assert!(cx.debug_bounds("web-failure").is_some(), "the failure shows");
}

/// A blank Browser tab lists recent addresses, which another tab adds to without telling it.
#[gpui::test]
fn a_blank_browser_tab_shows_new_recent_addresses(cx: &mut TestAppContext) {
    let (_dir, shell, cx, _folder, _printing, _browser, _simulator) = open_web(cx);
    shell.update_in(cx, |shell, window, cx| shell.open_new_tab_kind(NewTabKind::Browser, window, cx));
    settle(&shell, cx);
    let browsers = drawn("BrowserView");
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(drawn("BrowserView"), browsers, "nothing new");
    // Another tab, not shown, goes somewhere.
    shell.update_in(cx, |_, window, cx| {
        let other = cx.new(|cx| BrowserView::new(None, window, cx));
        other.update(cx, |other, cx| other.navigate("https://example.org/".into(), window, cx));
    });
    shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(drawn("BrowserView") - browsers, 1, "the blank tab lists it");
}

/// Each new screen picture draws the Mobile tab again, and nothing else.
#[gpui::test]
fn a_new_screen_picture_draws_the_mobile_tab(cx: &mut TestAppContext) {
    let (_dir, _shell, cx, _folder, _printing, _browser, simulator) = open_web(cx);
    let (browsers, simulators, terminals) = (drawn("BrowserView"), drawn("SimulatorView"), drawn("TerminalView"));
    simulator.update(cx, |view, cx| view.land_shot(Ok(screen_png(0x20)), cx));
    cx.run_until_parked();
    assert_eq!(drawn("SimulatorView") - simulators, 1, "the new picture");
    assert_eq!((drawn("BrowserView"), drawn("TerminalView")), (browsers, terminals));
}

/// A bot's steps say how long ago each was; nothing notifies as time passes, so the tab checks.
#[gpui::test]
fn a_mobile_tabs_step_times_move_on(cx: &mut TestAppContext) {
    let (_dir, shell, cx, _folder, _printing, _browser, simulator) = open_web(cx);
    simulator.update(cx, |view, cx| view.push_step("Tap Sign in".into(), None, cx));
    settle(&shell, cx);
    let now = loomfox_core::time::now_secs();
    let simulators = drawn("SimulatorView");
    simulator.update(cx, |view, cx| view.tick(now, cx));
    cx.run_until_parked();
    assert_eq!(drawn("SimulatorView"), simulators, "still \u{201c}now\u{201d}");
    simulator.update(cx, |view, cx| view.tick(now + 180, cx));
    cx.run_until_parked();
    assert_eq!(drawn("SimulatorView") - simulators, 1, "\u{201c}3m\u{201d} now");
}

/// A Design tab is cached like the rest: a terminal printing beside it doesn't draw it again;
/// a reload, choosing another page and Use do.
#[gpui::test]
fn a_design_tab_draws_only_when_its_design_changes(cx: &mut TestAppContext) {
    let (dir, shell, cx, _folder, _right, mut printing) = open(cx);
    loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
    loomfox_core::channel::vouch_on_this_thread();
    let company = dir.path().join("loomfox/globes/demo/companies/opn");
    let new = loomfox_core::design::NewDesign { name: "Login".into(), project: "forge".into(), created_from: None, first_page: Some("Sign in".into()) };
    loomfox_core::design::create(&company, new).unwrap();
    loomfox_core::design::add_page(&company, "login", "Reset").unwrap();
    let draft = |html: &'static str| loomfox_core::design::Draft {
        target: loomfox_core::design::Target::Next,
        html,
        assets: None,
        title: Some("Plain".into()),
        author: loomfox_core::design::Author::Bot("fern".into()),
    };
    loomfox_core::design::save_version(&company, "login", "sign-in", draft("<h1>Sign in</h1>")).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    // Opened in the focused pane, on the right; the left terminal prints.
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("login", window, cx));
    settle(&shell, cx);
    let before = drawn("DesignTab");
    assert!(before > 0, "it shows");
    for n in 0..20 {
        print(&mut printing, &format!("line {n}"), cx);
    }
    assert_eq!(drawn("DesignTab"), before, "a terminal printing doesn't draw it");

    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    settle(&shell, cx);
    assert!(drawn("DesignTab") > before, "a reload does");
    let before = drawn("DesignTab");
    shell.update_in(cx, |shell, _, cx| {
        shell.ds.page = Some("reset".into());
        cx.notify();
    });
    settle(&shell, cx);
    assert!(drawn("DesignTab") > before, "another page does");
    shell.update_in(cx, |shell, _, cx| {
        shell.ds.page = Some("sign-in".into());
        cx.notify();
    });
    settle(&shell, cx);
    let before = drawn("DesignTab");
    shell.update_in(cx, |shell, _, cx| shell.ds_choose("a", cx));
    settle(&shell, cx);
    assert!(drawn("DesignTab") > before, "choosing a frame does");
}

/// The design canvas let show again (back in front after another tab, or a menu over it
/// closed) has the cached Design tab draw afresh, so the canvas's paint places its web view.
#[gpui::test]
fn a_design_tab_back_in_front_draws_afresh(cx: &mut TestAppContext) {
    let (dir, shell, cx, folder, _right, _left) = open(cx);
    loomfox_core::git::use_trust_file_on_this_thread(dir.path().join("state/trusted-repos.toml"));
    loomfox_core::channel::vouch_on_this_thread();
    let company = dir.path().join("loomfox/globes/demo/companies/opn");
    let new = loomfox_core::design::NewDesign { name: "Login".into(), project: "forge".into(), created_from: None, first_page: Some("Sign in".into()) };
    loomfox_core::design::create(&company, new).unwrap();
    let draft = loomfox_core::design::Draft {
        target: loomfox_core::design::Target::Next,
        html: "<h1>Sign in</h1>",
        assets: None,
        title: Some("Plain".into()),
        author: loomfox_core::design::Author::Bot("fern".into()),
    };
    loomfox_core::design::save_version(&company, "login", "sign-in", draft).unwrap();
    shell.update_in(cx, |shell, _, cx| shell.reload(cx));
    cx.run_until_parked();
    shell.update_in(cx, |shell, window, cx| shell.open_design_tab("login", window, cx));
    settle(&shell, cx);
    assert!(!shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).suppressed()), "the canvas shows in front");
    // Back in front after another tab: shown again.
    let (pane, ix) = shell.read_with(cx, |shell, _| {
        let set = &shell.tab_sets[&folder];
        let pane = set.focused;
        (pane, set.panes[&pane].active)
    });
    shell.update_in(cx, |shell, window, cx| shell.new_tab(crate::shell::organisms::terminal_view::Launch::Shell, window, cx));
    settle(&shell, cx);
    assert!(shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).suppressed()), "hidden behind the terminal");
    shell.update_in(cx, |shell, window, cx| shell.activate_in(pane, ix, window, cx));
    settle(&shell, cx);
    assert!(!shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).suppressed()), "shown again in front");
    // The + menu over it hides it; closed, nothing the tab shows changed, yet it draws afresh.
    shell.update_in(cx, |shell, window, cx| shell.open_menu(window, cx));
    settle(&shell, cx);
    assert!(shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).suppressed()), "hidden under the menu");
    let before = drawn("DesignTab");
    shell.update_in(cx, |shell, _, cx| shell.close_menu(cx));
    settle(&shell, cx);
    assert!(!shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).suppressed()), "shown again");
    assert!(drawn("DesignTab") > before, "drawn again, so the canvas is placed");
    assert!(!shell.read_with(cx, |shell, cx| shell.ds.canvas.read(cx).stale()), "and drawn since");
}
