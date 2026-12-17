//! The macOS menu bar: Apple's standard menus in their usual order, plus Company. Every item
//! dispatches an action; the Shell (or the focused text field or terminal) handles it, and an
//! item whose action has no handler right now is greyed out by macOS, so nothing is a no-op.
//! The bar is rebuilt when what it shows changes (the Needs you count, checkmarks, recent
//! projects, the companies). Mode switching is on ⌃⌘1–3 so ⌘1–9 stay the tabs'.

use std::path::PathBuf;

use gpui::{Action, App, KeyBinding, Menu, MenuItem, SystemMenuType};

use crate::shell::{
    ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6, ActivateTab7, ActivateTab8,
    ActivateTab9, CloseTab, NewTerminal,
};

gpui::actions!(
    loomfox,
    [
        About,
        CheckForUpdates,
        OpenSettings,
        SetUpLoomfox,
        InstallCommand,
        HideApp,
        HideOthers,
        QuitApp,
        NewTask,
        NewProject,
        AddFolder,
        OpenFolder,
        CloneRepo,
        NewWorker,
        NewCompany,
        NewGlobe,
        ShowGlobesInFinder,
        CloseWindow,
        Undo,
        Redo,
        Cut,
        CopySelection,
        Paste,
        SelectAll,
        Find,
        FindInFiles,
        ShowCompanies,
        ShowCode,
        ShowMarket,
        Search,
        ToggleSidebar,
        ToggleFilesPanel,
        ToggleStatusBar,
        ToggleMenuBarIcon,
        ZoomIn,
        ZoomOut,
        ActualSize,
        ToggleFullScreen,
        NeedsYou,
        CompanyHome,
        OrgChart,
        Spend,
        PauseAllWorkers,
        ResumeAllWorkers,
        CompanySettings,
        Minimize,
        ZoomWindow,
        NextTab,
        PreviousTab,
        BringAllToFront,
        Help,
        KeyboardShortcuts,
        CliHelp,
        ReleaseNotes,
        ReportProblem,
    ]
);

/// File › Open Recent: a project folder.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = loomfox, no_json)]
pub struct OpenRecent {
    pub path: PathBuf,
}

/// Company › Switch Company: the company at this index.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = loomfox, no_json)]
pub struct SwitchCompany {
    pub ix: usize,
}

/// View › Globes: the globe at this index (as the switcher lists them).
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = loomfox, no_json)]
pub struct SwitchGlobe {
    pub ix: usize,
}

/// Company › Find a Company…: the rail's company search.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = loomfox, no_json)]
pub struct FindCompany;

/// Company › Find a Company…. ⌘F and ⇧⌘F are Find's and Find in Files'.
pub const FIND_COMPANY_KEYS: &str = "alt-cmd-f";

/// File › New Globe…. ⇧⌘N is New Project's already.
pub const NEW_GLOBE_KEYS: &str = "alt-cmd-n";

/// Switching to the globe at `ix` (0-based) in the switcher's order: ⌥⌘1–⌥⌘9 (⌘1–9 are the tabs',
/// ⌃⌘1–3 the modes').
pub fn switch_globe_keys(ix: usize) -> Option<&'static str> {
    const KEYS: [&str; 9] =
        ["alt-cmd-1", "alt-cmd-2", "alt-cmd-3", "alt-cmd-4", "alt-cmd-5", "alt-cmd-6", "alt-cmd-7", "alt-cmd-8", "alt-cmd-9"];
    KEYS.get(ix).copied()
}

/// Window › Go to Tab › Tab N (shares ⌘1–9 with the tab bar).
fn tab_action(n: usize) -> Box<dyn Action> {
    match n {
        1 => Box::new(ActivateTab1),
        2 => Box::new(ActivateTab2),
        3 => Box::new(ActivateTab3),
        4 => Box::new(ActivateTab4),
        5 => Box::new(ActivateTab5),
        6 => Box::new(ActivateTab6),
        7 => Box::new(ActivateTab7),
        8 => Box::new(ActivateTab8),
        _ => Box::new(ActivateTab9),
    }
}

/// What the menu bar shows that changes while the app runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuState {
    /// Company › Needs You's count.
    pub needs: usize,
    /// File › Open Recent: (name, folder), newest first.
    pub recent: Vec<(String, PathBuf)>,
    /// Company › Switch Company: names, and which one is shown.
    pub companies: Vec<String>,
    pub company: usize,
    /// View › Globes: names, and which one is active.
    pub globes: Vec<String>,
    pub globe: usize,
    pub mode: usize,
    pub sidebar: bool,
    pub files_panel: bool,
    pub status_bar: bool,
    /// View › Show in Menu Bar: the fox in the macOS menu bar.
    pub menu_bar_icon: bool,
    pub full_screen: bool,
    /// Tabs in the focused pane, for Window › Go to Tab.
    pub tabs: usize,
}

/// The app's key bindings that belong to menu items (⌘T, ⌘W and ⌘1–9 are bound in
/// [`crate::shell::bind_keys`]). Global, so the menu shows them.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", QuitApp, None),
        KeyBinding::new("cmd-n", NewTask, None),
        KeyBinding::new("shift-cmd-n", NewProject, None),
        KeyBinding::new("shift-cmd-o", AddFolder, None),
        KeyBinding::new("cmd-o", OpenFolder, None),
        KeyBinding::new("shift-cmd-g", CloneRepo, None),
        KeyBinding::new("shift-cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("shift-cmd-z", Redo, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-c", CopySelection, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
        KeyBinding::new("cmd-f", Find, None),
        KeyBinding::new("shift-cmd-f", FindInFiles, None),
        KeyBinding::new("ctrl-cmd-1", ShowCompanies, None),
        KeyBinding::new("ctrl-cmd-2", ShowCode, None),
        KeyBinding::new("ctrl-cmd-3", ShowMarket, None),
        KeyBinding::new("cmd-k", Search, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("alt-cmd-b", ToggleFilesPanel, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ActualSize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("shift-cmd-i", NeedsYou, None),
        KeyBinding::new("alt-cmd-p", PauseAllWorkers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("cmd-/", KeyboardShortcuts, None),
        KeyBinding::new(NEW_GLOBE_KEYS, NewGlobe, None),
        KeyBinding::new(FIND_COMPANY_KEYS, FindCompany, None),
    ]);
    cx.bind_keys(
        (0..9).filter_map(|ix| switch_globe_keys(ix).map(|keys| KeyBinding::new(keys, SwitchGlobe { ix }, None))),
    );
}

fn item(name: &str, action: impl Action) -> MenuItem {
    MenuItem::action(name.to_string(), action)
}

/// The whole menu bar for `state`.
pub fn menus(state: &MenuState) -> Vec<Menu> {
    let recent: Vec<MenuItem> = state
        .recent
        .iter()
        .map(|(name, path)| MenuItem::action(name.clone(), OpenRecent { path: path.clone() }))
        .collect();
    let switch: Vec<MenuItem> = state
        .companies
        .iter()
        .enumerate()
        .map(|(ix, name)| MenuItem::action(name.clone(), SwitchCompany { ix }).checked(ix == state.company))
        .collect();
    let globes: Vec<MenuItem> = state
        .globes
        .iter()
        .enumerate()
        .map(|(ix, name)| MenuItem::action(name.clone(), SwitchGlobe { ix }).checked(ix == state.globe))
        .collect();
    let needs = if state.needs > 0 { format!("Needs You · {}", state.needs) } else { "Needs You".to_string() };
    let tabs: Vec<MenuItem> = (1..=9)
        .map(|n| MenuItem::Action {
            name: if n == 9 { "Last Tab".into() } else { format!("Tab {n}").into() },
            action: tab_action(n),
            os_action: None,
            checked: false,
            // Last Tab goes wherever the end is; Tab N only exists with N tabs.
            disabled: if n == 9 { state.tabs == 0 } else { n > state.tabs },
        })
        .collect();
    vec![
        Menu::new("Loomfox").items([
            item("About Loomfox", About),
            item("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            item("Settings…", OpenSettings),
            item("Set Up Loomfox…", SetUpLoomfox),
            item("Install the loomfox Command…", InstallCommand),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            item("Hide Loomfox", HideApp),
            item("Hide Others", HideOthers),
            MenuItem::separator(),
            item("Quit Loomfox", QuitApp),
        ]),
        Menu::new("File").items([
            item("New Task…", NewTask),
            item("New Terminal", NewTerminal),
            MenuItem::separator(),
            item("New Project…", NewProject),
            item("Add Folder…", AddFolder),
            item("Open a Folder…", OpenFolder),
            item("Clone from a Git Repo…", CloneRepo),
            item("Hire Bot…", NewWorker),
            item("New Company…", NewCompany),
            item("New Globe…", NewGlobe),
            item("Show Globes in Finder", ShowGlobesInFinder),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new("Open Recent").items(recent).disabled(state.recent.is_empty())),
            MenuItem::separator(),
            item("Close Tab", CloseTab),
            item("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            item("Undo", Undo),
            item("Redo", Redo),
            MenuItem::separator(),
            item("Cut", Cut),
            item("Copy", CopySelection),
            item("Paste", Paste),
            item("Select All", SelectAll),
            MenuItem::separator(),
            item("Find", Find),
            item("Find in Files", FindInFiles),
            item("Search Loomfox…", Search),
        ]),
        Menu::new("View").items([
            item("Companies", ShowCompanies).checked(state.mode == 0),
            item("Code", ShowCode).checked(state.mode == 1),
            item("Market", ShowMarket).checked(state.mode == 2),
            MenuItem::submenu(Menu::new("Globes").items(globes).disabled(state.globes.len() < 2)),
            MenuItem::separator(),
            item("Search", Search),
            MenuItem::separator(),
            item("Show Sidebar", ToggleSidebar).checked(state.sidebar),
            item("Show Files Panel", ToggleFilesPanel).checked(state.files_panel),
            item("Show Status Bar", ToggleStatusBar).checked(state.status_bar),
            item("Show in Menu Bar", ToggleMenuBarIcon).checked(state.menu_bar_icon),
            MenuItem::separator(),
            item("Zoom In", ZoomIn),
            item("Zoom Out", ZoomOut),
            item("Actual Size", ActualSize),
            MenuItem::separator(),
            item(if state.full_screen { "Exit Full Screen" } else { "Enter Full Screen" }, ToggleFullScreen),
        ]),
        Menu::new("Company").items([
            MenuItem::action(needs, NeedsYou),
            item("Home", CompanyHome),
            item("Org Chart", OrgChart),
            item("Spend", Spend),
            MenuItem::separator(),
            item("Pause All Bots…", PauseAllWorkers),
            item("Resume All Bots…", ResumeAllWorkers),
            MenuItem::separator(),
            item("Find a Company…", FindCompany),
            MenuItem::submenu(Menu::new("Switch Company").items(switch).disabled(state.companies.len() < 2)),
            item("Company Settings…", CompanySettings),
        ]),
        Menu::new("Window").items([
            item("Minimize", Minimize),
            item("Zoom", ZoomWindow),
            MenuItem::separator(),
            item("Next Tab", NextTab),
            item("Previous Tab", PreviousTab),
            MenuItem::submenu(Menu::new("Go to Tab").items(tabs)),
            MenuItem::separator(),
            item("Bring All to Front", BringAllToFront),
        ]),
        Menu::new("Help").items([
            item("Loomfox Help", Help),
            item("Keyboard Shortcuts", KeyboardShortcuts),
            item("Using the loomfox CLI", CliHelp),
            MenuItem::separator(),
            item("Release Notes", ReleaseNotes),
            item("Report a Problem…", ReportProblem),
        ]),
    ]
}

/// Every action item, depth first: (menu path like "File › New Task…", its action), leaving
/// out items the bar shows greyed whatever the focus (Tab 4 with three tabs, an empty Open Recent).
pub fn items(menus: &[Menu]) -> Vec<(String, Box<dyn Action>)> {
    fn walk(prefix: &str, items: &[MenuItem], out: &mut Vec<(String, Box<dyn Action>)>) {
        for item in items {
            match item {
                MenuItem::Action { name, action, disabled: false, .. } => {
                    out.push((format!("{prefix} › {name}"), action.boxed_clone()))
                },
                MenuItem::Submenu(menu) if !menu.disabled => {
                    walk(&format!("{prefix} › {}", menu.name), &menu.items, out)
                },
                _ => {},
            }
        }
    }
    let mut out = Vec::new();
    for menu in menus {
        walk(&menu.name, &menu.items, &mut out);
    }
    out
}

/// Shortcuts that aren't on a menu: (what, keystroke).
pub const ELSEWHERE: [(&str, &str); 2] =
    [("Start the last agent again", "alt-cmd-t"), ("Save (in a Markdown file)", "cmd-s")];

/// What a keystroke looks like in a menu: "shift-cmd-n" → "⇧⌘N".
pub fn shortcut_text(keystroke: &str) -> String {
    let mut parts: Vec<&str> = keystroke.split('-').collect();
    // "cmd--" splits into ["cmd", "", ""].
    let key = if keystroke.ends_with("--") {
        parts.truncate(parts.len() - 2);
        "-".to_string()
    } else {
        parts.pop().unwrap_or_default().to_string()
    };
    let mut text = String::new();
    for (name, glyph) in [("ctrl", "⌃"), ("alt", "⌥"), ("shift", "⇧"), ("cmd", "⌘")] {
        if parts.contains(&name) {
            text.push_str(glyph);
        }
    }
    let key = match key.as_str() {
        "tab" => "⇥".to_string(),
        "-" => "−".to_string(),
        other => other.to_uppercase(),
    };
    text + &key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_bar_has_apples_menus_and_company() {
        let state = MenuState {
            needs: 4,
            recent: vec![("Website".into(), PathBuf::from("/tmp/website"))],
            companies: vec!["Kitsune Studio".into(), "Den Labs".into()],
            globes: vec!["Mina's globe".into(), "Client work".into()],
            tabs: 2,
            ..Default::default()
        };
        let menus = menus(&state);
        let names: Vec<&str> = menus.iter().map(|menu| menu.name.as_ref()).collect();
        assert_eq!(names, ["Loomfox", "File", "Edit", "View", "Company", "Window", "Help"]);
        let items = items(&menus);
        let paths: Vec<&str> = items.iter().map(|(path, _)| path.as_str()).collect();
        for wanted in [
            "Company › Needs You · 4",
            "File › Open Recent › Website",
            "Company › Switch Company › Den Labs",
            "View › Globes › Client work",
            "File › New Globe…",
            "Company › Find a Company…",
            "Edit › Search Loomfox…",
            "Window › Go to Tab › Tab 2",
            "Window › Go to Tab › Last Tab",
            "Help › Keyboard Shortcuts",
        ] {
            assert!(paths.contains(&wanted), "{wanted} missing from {paths:?}");
        }
        assert!(!paths.contains(&"Window › Go to Tab › Tab 3"), "Tab 3 of 2 is greyed out");
        // Quit keeps every session: there is no quit that ends them.
        assert!(paths.contains(&"Loomfox › Quit Loomfox"), "{paths:?}");
        assert!(!paths.iter().any(|path| path.contains("Quit Completely")), "{paths:?}");
        // Names are unique, so a path finds one item.
        let mut sorted = paths.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), paths.len());
    }

    /// Every item's action has a handler somewhere: the Shell's root, a text field or a terminal.
    /// (Whether it applies right now is the harness's `menus` step, run by the sweep.)
    #[test]
    fn every_menu_item_has_a_handler() {
        let sources = [
            include_str!("shell.rs"),
            include_str!("shell/organisms/menu_bar.rs"),
            include_str!("ui/input.rs"),
            include_str!("shell/organisms/terminal_view.rs"),
        ]
        .concat();
        let state = MenuState {
            recent: vec![("Website".into(), PathBuf::from("/tmp/website"))],
            companies: vec!["Kitsune Studio".into(), "Den Labs".into()],
            globes: vec!["Mina's globe".into(), "Client work".into()],
            tabs: 9,
            ..Default::default()
        };
        for (path, action) in items(&menus(&state)) {
            let name = action.name().rsplit("::").next().unwrap_or_default();
            let handled =
                sources.contains(&format!(": &{name},")) || sources.contains(&format!(": &crate::app_menu::{name},"));
            assert!(handled, "{path} ({name}) has no on_action handler");
        }
    }

    #[test]
    fn shortcuts_read_as_macos_writes_them() {
        assert_eq!(shortcut_text("shift-cmd-n"), "⇧⌘N");
        assert_eq!(shortcut_text("ctrl-cmd-1"), "⌃⌘1");
        assert_eq!(shortcut_text("cmd--"), "⌘−");
        assert_eq!(shortcut_text("ctrl-shift-tab"), "⌃⇧⇥");
        assert_eq!(shortcut_text("alt-cmd-h"), "⌥⌘H");
        assert_eq!(shortcut_text(NEW_GLOBE_KEYS), "⌥⌘N");
        assert_eq!(shortcut_text(FIND_COMPANY_KEYS), "⌥⌘F");
        assert_eq!(switch_globe_keys(0).map(shortcut_text).as_deref(), Some("⌥⌘1"));
        assert_eq!(switch_globe_keys(9), None);
    }
}
