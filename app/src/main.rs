//! Loomfox: one desktop app with three modes. This is the Code mode shell.
// A Windows release build is a GUI program, so opening it shows no console window behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// `t!` everywhere in the app: rust-i18n's lookup, then the Korean particle after a filled-in
// name picked to fit it ("Fern이", "Reed가"; see `i18n::particles`). Defined before the modules
// so it is the `t!` they see.
macro_rules! t {
    ($($all:tt)*) => {
        $crate::i18n::particles(rust_i18n::t!($($all)*))
    };
}

mod activity;
mod app_menu;
mod commands;
mod cloud_account;
mod cloud_computer;
mod data;
mod file_drop;
mod files;
mod foreground;
mod pan_zoom;
mod panes;
mod plan_usage;
mod platform;
mod probe;
mod render_stats;
// The menu bar fox's menu: macOS draws it; tests and the screenshot harness read it.
#[cfg(any(target_os = "macos", test, feature = "screenshot"))]
mod fox_menu;
mod notify;
mod search;
mod shell;
#[cfg(target_os = "macos")]
mod status_item;
mod tabs;
mod tokens;
mod host;
mod i18n;
#[cfg(feature = "hot-reload")]
mod hot_reload_log;
mod update;
mod ui_state;
// rust-i18n's `t!` is wrapped by the app's own (top of this file).
extern crate rust_i18n;

mod window_state;
// hyuskui's atoms (ui/, kept as the registry has them) name crate::theme and crate::icons.
use tokens::{icons, theme};
// Copied in from the hyuskui registry; kept as the registry has it.
#[allow(
    clippy::collapsible_if,
    clippy::chars_next_cmp,
    clippy::wrong_self_convention,
    clippy::unwrap_or_default,
    clippy::new_ret_no_self
)]
mod ui;

// The app's words (locales/en.yml, locales/ko.yml), compiled in; `t!` looks them up in the
// language `i18n::apply` set, and English fills any key a language lacks.
rust_i18n::i18n!("locales", fallback = "en");

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size};

fn main() {
    // `loomfox hook ...`: an agent reporting its state into a session file (see loomfox-agents).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("hook") {
        match loomfox_agents::hook::run(&args[1..], std::io::stdin()) {
            Ok(output) => {
                if let Some(print) = output.print {
                    println!("{print}");
                }
                if let (Some(session), Some(dir)) = (output.deliver_to, host::dir()) {
                    host::wake::deliver(&dir, &session, false);
                }
            },
            Err(error) => {
                eprintln!("loomfox hook: {error}");
                std::process::exit(1);
            },
        }
        return;
    }
    // `shim`, `which-real`, `hook-settings`: a tab's `claude`/`codex` wrapper (see host::shims).
    if let Some(result) = host::shims::run(&args) {
        match result {
            Ok(print) => println!("{print}"),
            Err(error) => {
                eprintln!("loomfox: {error}");
                std::process::exit(127);
            },
        }
        return;
    }
    // `loomfox session-host`: the background process that keeps tabs' programs (see host.rs).
    if args.first().map(String::as_str) == Some("session-host") {
        let Some(dir) = host::dir() else {
            eprintln!("loomfox session-host: no HOME");
            std::process::exit(1);
        };
        // Never one host inside another's session: a bot could start one there, on a folder of
        // its own, to vouch for what it writes.
        let vouches = host::may_serve(&dir).unwrap_or_else(|why| {
            eprintln!("loomfox session-host: {why}");
            std::process::exit(1);
        });
        // SIGTERM, SIGINT and SIGHUP stop it tidily: its sessions end, then it exits 0.
        loomfox_core::platform::catch_stop();
        // The app starts it; the notes it writes (a run stopped at a trust prompt) are Loomfox's.
        if vouches {
            loomfox_core::channel::vouch_for_own_posts();
            // Debug builds (tests, whose bots come and go) leave that to the test.
            if !cfg!(debug_assertions) && !cfg!(feature = "screenshot") {
                loomfox_core::kept::migrate_hired(&loomfox_core::kept::roots_served(host::data_root()));
            }
        }
        if let Err(error) = host::server::run_in(&dir, host::data_root()) {
            eprintln!("loomfox session-host: {error}");
            std::process::exit(1);
        }
        return;
    }
    // `loomfox-app phone-helper`: the phone listener while the window is closed, started by the
    // service Loomfox installs (loomfox_bridge::helper). It writes your phone's posts as you, as
    // the window's listener does; `helper::run` vouches for them once it has checked it wasn't
    // started from a bot's session, so a helper that refuses never vouches.
    if args.first().map(String::as_str) == Some(loomfox_bridge::helper::unit::ARG) {
        std::process::exit(loomfox_bridge::helper::run(&args[1..]));
    }
    // Only the window's process: `hook` and the shims answer on stdout.
    // The notes it writes as Loomfox are kept as its own; agents' commands never vouch for theirs.
    loomfox_core::channel::vouch_for_own_posts();
    // Once: the bots hired now are kept as hired; from then on a bot folder with no record
    // waits as a hire. Never from a screenshot run, whose folder is a fixture's.
    if !cfg!(feature = "screenshot") {
        loomfox_core::kept::migrate_hired(&loomfox_core::kept::roots_served(loomfox_host::data_root()));
    }
    #[cfg(feature = "hot-reload")]
    hot_reload_log::init();
    let app = gpui_platform::application();
    // An offscreen screenshot run starts as an accessory app (no Dock icon, no menu bar), so a
    // sweep of them never takes focus from what the user is doing. Its window still draws.
    #[cfg(target_os = "macos")]
    let app = if screenshot_run() { app.with_windowing(gpui::WindowingRequest::Headless) } else { app };
    // Closing the window only hides Loomfox (see `open_main_window`), so clicking the Dock icon
    // shows it again. With no window at all, a new one picks up the session host's tabs.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main_window(cx);
        }
        cx.activate(true);
    });
    app.run(|cx: &mut App| {
        // This thread draws the window: an edit that has to wait says so instead of freezing it.
        loomfox_core::record_lock::wait_briefly_on_this_thread();
        // Copies of a DM's attachments that a crash left behind (a call removes its own).
        if let Some(state) = ui_state::state_dir() {
            loomfox_core::record_lock::prepare();
            loomfox_core::dm_read::sweep(&state, loomfox_core::dm_read::STALE_AFTER);
        }
        theme::init(cx);
        tokens::fonts::load(cx);
        i18n::apply(ui_state::UiState::load().view.language);
        shell::bind_keys(cx);
        app_menu::bind_keys(cx);
        // The fox in the menu bar, unless this is an offscreen screenshot run.
        #[cfg(target_os = "macos")]
        if !screenshot_run() {
            status_item::install(ui_state::UiState::load().view.menu_bar_icon, |cx| open_main_window(cx).into(), cx);
        }
        let window = open_main_window(cx);
        if !screenshot_run() {
            cx.activate(true);
            // A banner's click or button (Approve, Open log…) reaches the window's shell.
            cx.on_system_notification_response(|response, cx| {
                let Some(window) = cx.windows().into_iter().next() else { return };
                let _ = window.update(cx, |view, window, cx| {
                    if let Ok(shell) = view.downcast::<shell::Shell>() {
                        shell.update(cx, |shell, cx| shell.notice_response(&response.tag, response.action_id.as_deref(), window, cx));
                    }
                });
            });
        }
        // `loomfox browser …` steps from agent sessions (bots' and yours); a screenshot run
        // takes them only when asked, so it never answers for an open Loomfox.
        if !screenshot_run() || std::env::var_os("LOOMFOX_SCREENSHOT_BROWSER").is_some() {
            shell::organisms::browser_bridge::start(window, cx);
            shell::organisms::simulator_bridge::start(window, cx);
        }
        // Dev: `LOOMFOX_OPEN_URL=https://example.com` opens a Browser tab on start; with
        // `LOOMFOX_LOG_PAGES=1` the page's address and title are printed as they change.
        if let Some(url) = std::env::var("LOOMFOX_OPEN_URL").ok().and_then(|url| shell::organisms::browser::normalize_url(&url)) {
            let _ = window.update(cx, |shell, window, cx| shell.open_url(url, window, cx));
        }
        // Dev: `LOOMFOX_OPEN_DESIGN=<id>` opens that design as a Design tab in the selected row
        // (with `LOOMFOX_DESIGNS=1`).
        if let Some(id) = std::env::var("LOOMFOX_OPEN_DESIGN").ok().filter(|id| !id.is_empty()) {
            let _ = window.update(cx, |shell, window, cx| shell.open_design_tab(&id, window, cx));
        }
        #[cfg(feature = "screenshot")]
        screenshot::schedule(window, cx);
    });
}

/// The Loomfox window.
fn open_main_window(cx: &mut App) -> gpui::WindowHandle<shell::Shell> {
    let mono = tokens::fonts::mono(cx);
    let window_bounds = if cfg!(feature = "screenshot") {
        // `LOOMFOX_SCREENSHOT_SIZE=1440x2200` draws a taller window, to see a long page whole.
        let (width, height) = std::env::var("LOOMFOX_SCREENSHOT_SIZE")
            .ok()
            .and_then(|size| {
                let (width, height) = size.split_once('x')?;
                Some((width.trim().parse::<f32>().ok()?, height.trim().parse::<f32>().ok()?))
            })
            .unwrap_or((1440.0, 900.0));
        WindowBounds::Windowed(Bounds::centered(None, size(px(width), px(height)), cx))
    } else {
        let displays: Vec<_> = cx.displays().iter().map(|display| display.bounds()).collect();
        let visible = cx
            .primary_display()
            .map(|display| display.visible_bounds())
            .unwrap_or_else(|| Bounds::centered(None, size(px(1440.0), px(900.0)), cx));
        window_state::opening_bounds(ui_state::UiState::load().window, &displays, visible)
    };
    cx.open_window(
        WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("Loomfox".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(shell::WINDOW_BUTTONS_AT), px(shell::WINDOW_BUTTONS_AT))),
            }),
            window_min_size: Some(size(px(1000.0), px(600.0))),
            // The screenshot check draws offscreen; its window never shows on screen.
            show: !screenshot_run(),
            focus: !screenshot_run(),
            ..Default::default()
        },
        |window, cx| {
            // The close button hides Loomfox instead of closing the window: closing it would end
            // the tabs whose programs run in this app rather than in the session host.
            let shell = cx.new(|cx| shell::Shell::new(data::root(), mono, window, cx));
            // Phones paired before: their link starts with the app. Never in a screenshot run.
            if !cfg!(feature = "screenshot") {
                shell.update(cx, |shell, cx| shell.start_phone_link_if_paired(cx));
            }
            // How the phone helper stands, once at launch (a helper of an older build is started
            // again). A screenshot run reads its made-up helper.
            shell.update(cx, |shell, cx| shell.refresh_helper(cx));
            // The Cloud computer, for Needs you: only when signed in to Loomfox Cloud (or a
            // screenshot run's fixture).
            shell.update(cx, |shell, cx| shell.start_cloud_watch(cx));
            let closing = shell.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                if !cfg!(feature = "screenshot") {
                    let saved = window_state::SavedWindow::from_bounds(window.window_bounds());
                    let _ = closing.update(cx, |shell, _| shell.remember_window(saved));
                }
                // A bot with unsaved changes asks first; its Save or Discard hides.
                if closing.update(cx, |shell, cx| shell.may_hide(cx)).unwrap_or(true) {
                    cx.hide();
                }
                false
            });
            shell
        },
    )
    .expect("failed to open the Loomfox window")
}

/// A `screenshot` build asked to draw offscreen and quit.
fn screenshot_run() -> bool {
    cfg!(feature = "screenshot") && std::env::var_os("LOOMFOX_SCREENSHOT").is_some()
}

#[cfg(feature = "screenshot")]
mod screenshot {
    use std::time::Duration;

    use gpui::{App, AsyncApp, WindowHandle, px};

    use crate::shell::Shell;

    /// Clicks with real mouse events, through the same `dispatch_event` path AppKit's events
    /// take, so hit testing, occlusion and click-outside handlers all run. Steps are separated by
    /// `;`: an element name from [`crate::probe`] (its center; `name>` for its right end,
    /// `name+x:y` from its top left), `@x:y` in window points, `wait:ms`, `state`, `list:prefix`
    /// to print recorded names, `wheel:DY@target` to scroll, `key:enter` to press a key, or `expect:text`. The shell's state is printed after each click.
    /// Returns false if an element was missing or an `expect:` didn't match.
    /// Draws the hidden window's next frame.
    fn redraw(window: WindowHandle<Shell>, cx: &mut AsyncApp) {
        // Hidden windows get no animation frames, so re-render the shell (not a cached frame).
        let _ = window.update(cx, |_, _, cx| cx.notify());
        // Not `window.update`: drawing renders the Shell, which that would hold.
        let any: gpui::AnyWindowHandle = window.into();
        let _ = gpui::AppContext::update_window(cx, any, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    /// Where a step points: `@x:y`, `name` (its center), `name>` (its right end) or
    /// `name+x:y` (from its top left).
    fn where_is(step: &str) -> Option<gpui::Point<gpui::Pixels>> {
        use gpui::point;
        match step.strip_prefix('@').and_then(|xy| xy.split_once(':')) {
            Some((x, y)) => x.parse::<f32>().ok().zip(y.parse::<f32>().ok()).map(|(x, y)| point(px(x), px(y))),
            None => match (step.strip_suffix('>'), step.split_once('+')) {
                (Some(name), _) => {
                    crate::probe::get(name).map(|bounds| point(bounds.right() - px(14.0), bounds.center().y))
                },
                (None, Some((name, offset))) => {
                    crate::probe::get(name).zip(offset.split_once(':')).and_then(|(bounds, (x, y))| {
                        let (x, y) = (x.parse::<f32>().ok()?, y.parse::<f32>().ok()?);
                        Some(point(bounds.origin.x + px(x), bounds.origin.y + px(y)))
                    })
                },
                (None, None) => crate::probe::get(step).map(|bounds| bounds.center()),
            },
        }
    }

    async fn clicks(window: WindowHandle<Shell>, steps: &str, cx: &mut AsyncApp) -> bool {
        use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point};
        let any: gpui::AnyWindowHandle = window.into();
        let mut failed = false;
        for step in steps.split(';').map(str::trim).filter(|step| !step.is_empty()) {
            if let Some(ms) = step.strip_prefix("wait:") {
                // A shown window keeps drawing while time passes; this one only draws when asked.
                // Drawing every frame-ish step lets exit animations (a modal a task closed) run
                // to the end, so a closed modal no longer covers the next click.
                const FRAME: u64 = 100;
                let mut left: u64 = ms.parse().unwrap_or(500);
                while left > 0 {
                    let step = left.min(FRAME);
                    cx.background_executor().timer(Duration::from_millis(step)).await;
                    redraw(window, cx);
                    left -= step;
                }
                continue;
            }
            // `shot:NAME` saves the window now, next to the run's screenshot as `{stem}-NAME.png`
            // (a frame of an animation, say).
            if let Some(name) = step.strip_prefix("shot:") {
                redraw(window, cx);
                let out = std::env::var_os("LOOMFOX_SCREENSHOT").map(std::path::PathBuf::from).map(|out| {
                    let stem = out.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
                    out.with_file_name(format!("{stem}-{name}.png"))
                });
                if let Some(out) = out
                    && let Ok(Ok(image)) = window.update(cx, |_, window, _| window.render_to_image())
                    && image.save(&out).is_ok()
                {
                    eprintln!("loomfox: saved {}", out.to_string_lossy());
                } else {
                    eprintln!("loomfox: FAIL shot {name}");
                    failed = true;
                }
                continue;
            }
            if let Some(wanted) = step.strip_prefix("expect:") {
                let state = window.update(cx, |shell, _, cx| shell.ui_state(cx)).unwrap_or_default();
                if state.contains(wanted) {
                    eprintln!("loomfox: ok {wanted}");
                } else {
                    eprintln!("loomfox: FAIL expected {wanted} in: {state}");
                    failed = true;
                }
                continue;
            }
            // `key:enter` presses a key (gpui's keystroke syntax: `shift-enter`, `escape`…) where
            // focus is, through the same path a real key takes.
            if let Some(key) = step.strip_prefix("key:") {
                redraw(window, cx);
                let any: gpui::AnyWindowHandle = window.into();
                let handled = match gpui::Keystroke::parse(key.to_string().leak()) {
                    Ok(keystroke) => any.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx)).unwrap_or(false),
                    Err(error) => {
                        eprintln!("loomfox: bad key {key}: {error}");
                        failed = true;
                        continue;
                    },
                };
                eprintln!("loomfox: pressed {key}: handled={handled}");
                continue;
            }
            // `wheel:DY@target` scrolls the list under `target` by DY points (negative is down).
            if let Some((dy, target)) = step.strip_prefix("wheel:").and_then(|rest| rest.split_once('@')) {
                redraw(window, cx);
                let (Some(position), Ok(dy)) = (where_is(target), dy.parse::<f32>()) else {
                    eprintln!("loomfox: wheel {step}: no such element");
                    failed = true;
                    continue;
                };
                let modifiers = Modifiers::default();
                let events = [
                    PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }),
                    PlatformInput::Scroll(gpui::ScrollEvent {
                        position,
                        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(dy))),
                        modifiers,
                        ..Default::default()
                    }),
                ];
                for event in events {
                    let _ = any.update(cx, |_, window, cx| window.dispatch_event(event, cx));
                }
                cx.background_executor().timer(Duration::from_millis(200)).await;
                redraw(window, cx);
                continue;
            }
            if step == "refresh" {
                let _ = window.update(cx, |shell, _, cx| shell.refresh_now(cx));
                cx.background_executor().timer(Duration::from_millis(800)).await;
                continue;
            }
            // Moves a folder of the fixture to the fixture's Trash, as if removed while the app runs.
            if let Some(path) = step.strip_prefix("trash:") {
                let root = std::env::var_os("LOOMFOX_ROOT").map(std::path::PathBuf::from);
                let trash = std::env::var_os("LOOMFOX_TRASH_DIR").map(std::path::PathBuf::from);
                let path = std::path::PathBuf::from(path);
                match (root, trash) {
                    (Some(root), Some(trash)) if path.starts_with(&root) && !path.as_os_str().is_empty() => {
                        let _ = std::fs::create_dir_all(&trash);
                        let target = trash.join(path.file_name().unwrap_or_default());
                        let moved = std::fs::rename(&path, &target);
                        eprintln!("loomfox: trashed {} ({moved:?})", path.display());
                    },
                    _ => {
                        eprintln!("loomfox: FAIL trash: only folders inside LOOMFOX_ROOT, with LOOMFOX_TRASH_DIR set");
                        failed = true;
                    },
                }
                continue;
            }
                        if step == "state" {
                let state = window.update(cx, |shell, _, cx| shell.ui_state(cx)).unwrap_or_default();
                eprintln!("loomfox: state: {state}");
                continue;
            }
            // `menus` prints every menu bar item and whether it applies now (has a handler on the
            // focused element's path); `menu:File › New Task…` runs one, as choosing it would.
            // `fox:<item>` does what picking that item of the menu bar fox's menu does
            // (`fox:list` names them all), with the menu as the app has it now.
            if let Some(wanted) = step.strip_prefix("fox:") {
                redraw(window, cx);
                let _ = any.update(cx, |_, window, cx| {
                    let Some(shell) = window.root::<Shell>().flatten() else { return };
                    let picked = shell.update(cx, |shell, cx| shell.pick_fox_menu_item(wanted, window, cx));
                    match picked {
                        Ok(text) => eprintln!("loomfox: menu bar item {text}"),
                        Err(error) => {
                            eprintln!("loomfox: FAIL {error}");
                            failed = true;
                        },
                    }
                });
                redraw(window, cx);
                continue;
            }
            if step == "menus" || step.starts_with("menu:") {
                redraw(window, cx);
                let wanted = step.strip_prefix("menu:");
                let _ = any.update(cx, |_, window, cx| {
                    let menus = window
                        .root::<Shell>()
                        .flatten()
                        .map(|shell| shell.read(cx).menu_bar_items())
                        .unwrap_or_default();
                    let mut found = false;
                    for (path, action) in menus {
                        let on = window.is_action_available(action.as_ref(), cx);
                        match wanted {
                            None => eprintln!("loomfox: menu {path} {}", if on { "on" } else { "off" }),
                            Some(wanted) if wanted == path => {
                                found = true;
                                if on {
                                    window.dispatch_action(action, cx);
                                    eprintln!("loomfox: chose {path}");
                                } else {
                                    eprintln!("loomfox: FAIL {path} is greyed out");
                                    failed = true;
                                }
                            },
                            _ => {},
                        }
                    }
                    if wanted.is_some() && !found {
                        eprintln!("loomfox: FAIL no menu item {}", wanted.unwrap_or_default());
                        failed = true;
                    }
                });
                cx.background_executor().timer(Duration::from_millis(200)).await;
                redraw(window, cx);
                continue;
            }
            // `sessions` checks that every tab's program still runs in the session host.
            // `second-window` opens another Loomfox window, which must pick up those same
            // sessions and show what they print next, then closes it for real: the sessions must
            // outlive it with no exit written to their session files. Use it last: one app keeps
            // one feed per session, so the first window's tabs stop getting output.
            if step == "sessions" || step == "second-window" {
                let Some(host) = crate::host::shared() else {
                    eprintln!("loomfox: FAIL no session host");
                    failed = true;
                    continue;
                };
                let running = |host: &crate::host::client::Host| -> Vec<(u64, String)> {
                    let mut ids: Vec<_> = host
                        .list()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|info| info.exited.is_none())
                        .map(|info| (info.id, info.meta["session"].as_str().unwrap_or_default().to_string()))
                        .collect();
                    ids.sort();
                    ids
                };
                let exits = |sessions: &[(u64, String)]| -> usize {
                    sessions
                        .iter()
                        .map(|(_, path)| {
                            std::fs::read_to_string(path).unwrap_or_default().matches(r#""event":"exit""#).count()
                        })
                        .sum()
                };
                let tabs = |window: WindowHandle<Shell>, cx: &mut AsyncApp| -> Vec<u64> {
                    let mut ids = window.update(cx, |shell, _, cx| shell.hosted_tabs(cx)).unwrap_or_default();
                    ids.sort();
                    ids
                };
                let before = running(&host);
                let shown = tabs(window, cx);
                let ids: Vec<u64> = before.iter().map(|(id, _)| *id).collect();
                if ids.is_empty() || !shown.iter().all(|id| ids.contains(id)) || shown.is_empty() {
                    eprintln!("loomfox: FAIL sessions: host runs {ids:?}, tabs show {shown:?}");
                    failed = true;
                    continue;
                }
                eprintln!("loomfox: ok {} sessions run in the host and show as tabs", ids.len());
                if step == "sessions" {
                    continue;
                }
                let exits_before = exits(&before);
                let second = cx.update(super::open_main_window);
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let picked = tabs(second, cx);
                let marker = "reattached-ok";
                for id in &picked {
                    let _ = host.type_into(*id, format!("echo {marker}\r").as_bytes());
                }
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let screens = second.update(cx, |shell, _, cx| shell.tab_screens(cx)).unwrap_or_default();
                let live = screens.iter().filter(|text| text.matches(marker).count() >= 2).count();
                if picked == shown && live == picked.len() {
                    eprintln!("loomfox: ok a new window picked up the same {} sessions and shows their output", live);
                } else {
                    eprintln!("loomfox: FAIL a new window shows {picked:?} ({live} live), not {shown:?}");
                    failed = true;
                }
                let any_second: gpui::AnyWindowHandle = second.into();
                let _ = gpui::AppContext::update_window(cx, any_second, |_, window, _| window.remove_window());
                cx.background_executor().timer(Duration::from_millis(1000)).await;
                let after = running(&host);
                if after == before && exits(&after) == exits_before {
                    eprintln!("loomfox: ok closing that window left every session running, with no exit written");
                } else {
                    eprintln!("loomfox: FAIL after closing a window: {before:?} became {after:?}");
                    failed = true;
                }
                continue;
            }
            // `size:name`: an element's width and height, as drawn last, then where (points).
            if let Some(name) = step.strip_prefix("size:") {
                match crate::probe::get(name) {
                    Some(bounds) => eprintln!(
                        "loomfox: size {name} {:.0}x{:.0} at {:.0},{:.0}",
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height),
                        f32::from(bounds.origin.x),
                        f32::from(bounds.origin.y)
                    ),
                    None => eprintln!("loomfox: size {name} none"),
                }
                continue;
            }
            if let Some(prefix) = step.strip_prefix("list:") {
                eprintln!("loomfox: elements {:?}", crate::probe::names(prefix));
                continue;
            }
            // `absent:prefix` fails when an element named so has been drawn since launch (names
            // are never forgotten): no skill rows on a bot's Profile, checked before Skills opens.
            if let Some(prefix) = step.strip_prefix("absent:") {
                redraw(window, cx);
                let shown = crate::probe::names(prefix);
                if shown.is_empty() {
                    eprintln!("loomfox: ok absent {prefix}");
                } else {
                    eprintln!("loomfox: FAIL {prefix} shown: {shown:?}");
                    failed = true;
                }
                continue;
            }
            // The window is hidden, so nothing draws on its own: draw now, so the element
            // positions are current.
            redraw(window, cx);
            // `drag:from>to` drags from one element to another (`hold:from>to` stops short of
            // letting go, for a picture of the drag); both ends take the forms below.
            let drag = step.strip_prefix("drag:").map(|rest| (rest, true)).or(step.strip_prefix("hold:").map(|rest| (rest, false)));
            if let Some((rest, release)) = drag {
                let ends = rest.split_once('>').map(|(from, to)| (where_is(from), where_is(to)));
                let Some((Some(from), Some(to))) = ends else {
                    eprintln!("loomfox: drag {rest}: no such element");
                    failed = true;
                    continue;
                };
                let modifiers = Modifiers::default();
                let send = |event: PlatformInput, cx: &mut AsyncApp| {
                    let _ = any.update(cx, |_, window, cx| window.dispatch_event(event, cx));
                };
                let button = MouseButton::Left;
                send(PlatformInput::MouseMove(MouseMoveEvent { position: from, pressed_button: None, modifiers }), cx);
                send(
                    PlatformInput::MouseDown(MouseDownEvent { button, position: from, modifiers, click_count: 1, first_mouse: false }),
                    cx,
                );
                // Several moves: a drag only starts past a few pixels.
                for n in 1..=12 {
                    let t = n as f32 / 12.0;
                    let position = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
                    send(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: Some(button), modifiers }), cx);
                    cx.background_executor().timer(Duration::from_millis(30)).await;
                    redraw(window, cx);
                }
                if release {
                    send(PlatformInput::MouseUp(MouseUpEvent { button, position: to, modifiers, click_count: 1 }), cx);
                }
                cx.background_executor().timer(Duration::from_millis(400)).await;
                redraw(window, cx);
                let state = window.update(cx, |shell, _, cx| shell.ui_state(cx)).unwrap_or_default();
                eprintln!("loomfox: dragged {rest}: {state}");
                continue;
            }
            // `type:text` types into whatever has focus; `key:name` presses one key ("tab").
            if let Some(text) = step.strip_prefix("type:") {
                for ch in text.chars() {
                    let key = ch.to_string();
                    let keystroke = gpui::Keystroke { key: key.clone(), key_char: Some(key), ..Default::default() };
                    let _ = any.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx));
                }
                redraw(window, cx);
                continue;
            }
            if let Some(key) = step.strip_prefix("key:") {
                // "cmd-backspace": modifiers and the key, as GPUI writes keystrokes.
                let keystroke = gpui::Keystroke::parse_with_os(key, gpui::OperatingSystem::Mac)
                    .ok()
                    .unwrap_or_else(|| gpui::Keystroke { key: key.to_string(), ..Default::default() });
                let _ = any.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx));
                redraw(window, cx);
                continue;
            }
            // `hover:name` only moves the pointer there, for hover cards and tooltips.
            if let Some(name) = step.strip_prefix("hover:") {
                let Some(position) = where_is(name) else {
                    eprintln!("loomfox: hover {name}: no such element");
                    failed = true;
                    continue;
                };
                let event = MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() };
                let _ = any.update(cx, |_, window, cx| window.dispatch_event(PlatformInput::MouseMove(event), cx));
                continue;
            }
            // `quick:name` clicks and goes straight on (no settling wait), for frames of what the
            // click starts.
            let (quick, step) = match step.strip_prefix("quick:") {
                Some(rest) => (true, rest),
                None => (false, step),
            };
            // `dbl:name` double-clicks; `mid:name` and `right:name` click with the middle or right
            // button.
            let (double, step) = match step.strip_prefix("dbl:") {
                Some(rest) => (true, rest),
                None => (false, step),
            };
            let (button, step) = match (step.strip_prefix("mid:"), step.strip_prefix("right:")) {
                (Some(rest), _) => (MouseButton::Middle, rest),
                (_, Some(rest)) => (MouseButton::Right, rest),
                _ => (MouseButton::Left, step),
            };
            let position = where_is(step);
            let Some(position) = position else {
                eprintln!("loomfox: click {step}: no such element");
                failed = true;
                continue;
            };
            let modifiers = Modifiers::default();
            let send = |event: PlatformInput, cx: &mut AsyncApp| {
                let _ = any.update(cx, |_, window, cx| window.dispatch_event(event, cx));
            };
            send(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }), cx);
            cx.background_executor().timer(Duration::from_millis(120)).await;
            send(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            cx.background_executor().timer(Duration::from_millis(60)).await;
            send(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
            if double {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                send(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position,
                        modifiers,
                        click_count: 2,
                        first_mouse: false,
                    }),
                    cx,
                );
                cx.background_executor().timer(Duration::from_millis(60)).await;
                send(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 2 }), cx);
            }
            if !quick {
                cx.background_executor().timer(Duration::from_millis(600)).await;
            }
            let state = window.update(cx, |shell, _, cx| shell.ui_state(cx)).unwrap_or_default();
            eprintln!(
                "loomfox: clicked {step} at ({:.0}, {:.0}): {state}",
                f32::from(position.x),
                f32::from(position.y)
            );
        }
        !failed
    }

    /// With `LOOMFOX_SCREENSHOT=path`, saves the window as drawn and quits. Optional:
    /// - `LOOMFOX_SCREENSHOT_OPEN_ALL=1` opens a shell tab in every row first.
    /// - `LOOMFOX_SCREENSHOT_NEEDS=text` runs `loomfox hook --status needs_you` for the first tab
    ///   of the row whose fox or branch contains `text`, as an agent's hook would.
    /// - `LOOMFOX_SCREENSHOT_WORKING=text` does the same with `--status working`.
    /// - `LOOMFOX_SCREENSHOT_SELECT=text` selects the first row whose fox or branch contains `text`.
    /// - `LOOMFOX_SCREENSHOT_MERGE=text` opens that row's Merge… form.
    /// - `LOOMFOX_SCREENSHOT_PROFILE=text` opens Edit profile for the first fox whose id or name
    ///   contains `text`.
    /// - `LOOMFOX_SCREENSHOT_BOT_CARD=text` opens the Bot profile card of the first fox whose id or
    ///   name contains `text` (`sheet:text`: its full profile sheet; `face:text`: the card beside the
    ///   header's face).
    /// - `LOOMFOX_SCREENSHOT_TYPE=text` types `text` into the active tab (`\n` is Enter).
    /// - `LOOMFOX_SCREENSHOT_NEW_TASK=1` / `LOOMFOX_SCREENSHOT_NEW_PROJECT=1` open those dialogs (their
    ///   first field focused, for `LOOMFOX_SCREENSHOT_KEYS`).
    /// - `LOOMFOX_SCREENSHOT_ADD_FOLDER=1` runs Add project › Browse folder… with the folder in
    ///   `LOOMFOX_SCREENSHOT_PICK_FOLDER` instead of the folder picker (which a check can't use;
    ///   Browse folder… clicked in a check uses it too).
    /// - `LOOMFOX_SCREENSHOT_PROJECT_MENU=N` opens the menu of the Nth project (by folder order);
    ///   `LOOMFOX_SCREENSHOT_REMOVE_PROJECT=N` / `_RENAME_PROJECT=N` open its Remove dialog / its settings page,
    ///   and `LOOMFOX_SCREENSHOT_MOVE_DOWN=N` moves it down.
    /// - `LOOMFOX_STATE_DIR` gives a check its own ui.json and activity.json (else it keeps none).
    /// - `LOOMFOX_SCREENSHOT_NEW_FOX=1` opens Settings › Hire a worker (with
    ///   `LOOMFOX_SCREENSHOT_REPORTS=1`, its Reports to menu too); any other value hires a worker of
    ///   that name through it.
    /// - `LOOMFOX_SCREENSHOT_HIRE=1` opens Hire a worker filled in; `LOOMFOX_SCREENSHOT_NEW_TASK_FOR=fox`
    ///   opens New task for that worker; `LOOMFOX_SCREENSHOT_WORKER=fox[:Section]` its page (on the tab that section is on); and
    ///   `LOOMFOX_SCREENSHOT_SCROLL=points` scrolls the Settings page down.
    /// - `LOOMFOX_SCREENSHOT_KEYS=cmd-t,cmd-alt-t` presses those keys with the terminal focused
    ///   and prints the tabs after.
    /// - `LOOMFOX_SCREENSHOT_MENU=1` opens the + menu; any other value is typed into its search.
    /// - `LOOMFOX_SCREENSHOT_FIND_COMPANY=1` opens Find a company; any other value is typed into it.
    /// - `LOOMFOX_SCREENSHOT_SUBMENU=claude` opens that agent's submenu in the menu.
    /// - `LOOMFOX_SCREENSHOT_COMPANY_FIND=text` opens ⌘K's search in Companies mode with `text`
    ///   typed (`1`: empty).
    /// - `LOOMFOX_SCREENSHOT_AGENTS=1` opens Agent settings.
    /// - `LOOMFOX_SCREENSHOT_WAKING=piper,wren:thinking` shows those bots woken in the open
    ///   channel (or its open thread), starting up or thinking for 12s; no run is started.
    ///   `reed:6` reads dispatch run 6 and its live session instead (Working with Stop).
    /// - `LOOMFOX_SCREENSHOT_DM_BUSY=1` shows the open DM's answer on its way, with Stop.
    /// - `LOOMFOX_SCREENSHOT_LOAD_DELAY=ms` holds a channel's read back that long (loading rows).
    /// - `LOOMFOX_SCREENSHOT_CHAT_BOTTOM=1` closes the channel's side panel and scrolls its
    ///   stream to the bottom, before the clicks (`=after`: after them, once the page settled).
    /// - `LOOMFOX_SCREENSHOT_THREAD=<post id>` opens that post's thread beside the channel.
    /// - `LOOMFOX_SCREENSHOT_PENDING=text` shows your post `text` sending there (`!text`: not
    ///   sent, with Retry); nothing is posted.
    /// - `LOOMFOX_SCREENSHOT_SETUP=auto` turns first-run setup on (screenshot builds leave it off,
    ///   so other checks never read the user's shell); `=settings` also opens Settings › Setup, `=general` Settings › General,
    ///   and `=0` to `=8` the setup flow at that step (`=phone` the phone step). Setup writes only into a home of the
    ///   check's own (`HOME` = `LOOMFOX_SKILLS_HOME`, with `LOOMFOX_BIN_DIR` inside).
    /// - `LOOMFOX_SCREENSHOT_HELPER=none` (or `installed`, `tailscale-running`, `tailscale-missing`,
    ///   `tailscale-stopped`, `off`, `not-running`, `failed`, `installing`) shows that made-up phone
    ///   helper in Settings › Computers & phones and the phone step; nothing touches the system's
    ///   services or Tailscale (see `phone_helper`).
    /// - `LOOMFOX_SCREENSHOT_CLOUD=asleep` (or `setup`, `ready`, `working`, `idle`, `usage`, `capped`,
    ///   `payment`, `cancelling`, `kept`, `gone`, `none`, `unreachable`) shows that made-up Cloud
    ///   computer; `LOOMFOX_SCREENSHOT_SETUP=computers` opens Settings › Computers & phones,
    ///   `=cloud` its page and `=cloud:cancel` the Cancel Pro sheet. Without a Cloud fixture it
    ///   is signed out; `=cloud:signin`, `=cloud:code` and `=cloud:wrong` open Loomfox Cloud
    ///   sign-in at its email step, its code step, and after a wrong code.
    /// - `LOOMFOX_SCREENSHOT_NEW_GLOBE=name` opens New globe with `name` typed.
    /// - `LOOMFOX_SCREENSHOT_SKILLS=fox` opens that fox's Skills & memories sheet.
    /// - `LOOMFOX_SCREENSHOT_OPEN=path` opens a file as the Files panel does.
    /// - `LOOMFOX_SCREENSHOT_NEW_TAB=browser|markdown|mobile` opens that tab kind, as the + menu does.
    /// - `LOOMFOX_SCREENSHOT_DEVICE=text` picks the first simulator whose name contains `text` in
    ///   the Mobile tab, then waits `LOOMFOX_SCREENSHOT_DEVICE_WAIT` ms (30000) for it to boot.
    /// - `LOOMFOX_SCREENSHOT_SIM_BOT=fern|boot|tap 200 400` has that bot take simulator steps
    ///   for its task as `loomfox simulator` does (`allow` answers its approval for the task,
    ///   `take` takes over); with `LOOMFOX_SCREENSHOT_SIM_FAKE` it never touches a simulator.
    /// - `LOOMFOX_SCREENSHOT_UPDATE=build-id` shows the Update Available card for that build id,
    ///   as if it had been installed over the app (Update stays disabled: there is no bundle).
    /// - `LOOMFOX_SCREENSHOT_UPDATE_STAGE=building:63:100:Compiling loomfox-term` shows build progress
    ///   (`bundling`, `installing` and `failed` too), as the footer chip with
    ///   `LOOMFOX_SCREENSHOT_UPDATE_HIDDEN=1`; `LOOMFOX_SCREENSHOT_UPDATE_RESTARTING=1` the restarting
    ///   card.
    /// - `LOOMFOX_SCREENSHOT_TOASTS=n` toasts the newest `n` notifications, as if just come in.
    /// - `LOOMFOX_SCREENSHOT_CLICKS=steps` clicks with real mouse events last (see [`clicks`]).
    pub fn schedule(window: WindowHandle<Shell>, cx: &mut App) {
        let Some(out) = std::env::var_os("LOOMFOX_SCREENSHOT") else {
            return;
        };
        let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let typed = env("LOOMFOX_SCREENSHOT_TYPE").map(|text| text.replace("\\n", "\r").replace('\n', "\r"));
        cx.spawn(async move |cx| {
            if env("LOOMFOX_SCREENSHOT_OPEN_ALL").is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.open_all(cx));
            }
            // Let the login shells print their prompts.
            cx.background_executor().timer(Duration::from_millis(4000)).await;
            if let Some(id) = env("LOOMFOX_SCREENSHOT_UPDATE") {
                let version = crate::update::version(&id).to_string();
                // A bundle that doesn't exist, so the button draws enabled but can't relaunch anything.
                let bundle = Some(std::env::temp_dir().join("loomfox-screenshot/Loomfox.app"));
                let available = crate::update::Available { id, version, bundle, source: None };
                let _ = window.update(cx, |shell, _, cx| shell.offer_update(Some(available), cx));
            }
            if let Some(stage) = env("LOOMFOX_SCREENSHOT_UPDATE_STAGE") {
                let mut parts = stage.splitn(4, ':');
                let stage = match parts.next() {
                    Some("bundling") => crate::update::Stage::Bundling,
                    Some("installing") => crate::update::Stage::Installing,
                    Some("failed") => crate::update::Stage::Failed,
                    _ => crate::update::Stage::Building,
                };
                let done = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let total = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let message = parts.next().unwrap_or_default().to_string();
                let build_id = "0.1.0+f607022".to_string();
                let hidden = env("LOOMFOX_SCREENSHOT_UPDATE_HIDDEN").is_some().then(|| build_id.clone());
                let status = crate::update::Status { stage, done, total, message, build_id };
                let _ = window.update(cx, |shell, _, cx| {
                    shell.show_progress(Some(status), cx);
                    if let Some(hidden) = hidden {
                        shell.hide_update_card(hidden, cx);
                    }
                });
            }
            if env("LOOMFOX_SCREENSHOT_UPDATE_RESTARTING").is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.show_restarting(cx));
            }
            let hooks = [
                ("LOOMFOX_SCREENSHOT_NEEDS", ["--status", "needs_you", "--detail", "Claude needs your permission to use Bash"]),
                ("LOOMFOX_SCREENSHOT_WORKING", ["--status", "working", "--detail", "Editing src/calendar.js"]),
            ];
            for (needle, args) in hooks.into_iter().filter_map(|(name, args)| Some((env(name)?, args))) {
                let session = window
                    .update(cx, |shell, _, cx| shell.find_row(&needle).and_then(|path| shell.session_of(&path, cx)))
                    .ok()
                    .flatten();
                match (session, std::env::current_exe()) {
                    (Some(session), Ok(exe)) => {
                        let status = loomfox_core::platform::command(exe)
                            .args(["hook", "--session"])
                            .arg(&session)
                            .args(args)
                            .status();
                        eprintln!("loomfox: hook into {}: {status:?}", session.display());
                    },
                    _ => eprintln!("loomfox: no session for {needle}"),
                }
            }
            if let Some(needle) = env("LOOMFOX_SCREENSHOT_SELECT") {
                let _ = window.update(cx, |shell, window, cx| {
                    if let Some(path) = shell.find_row(&needle) {
                        shell.select_path(path, window, cx);
                    }
                });
            }
            // The task row's Merge… form, as its menu opens it.
            if let Some(needle) = env("LOOMFOX_SCREENSHOT_MERGE") {
                let _ = window.update(cx, |shell, window, cx| {
                    if let Some(path) = shell.find_row(&needle) {
                        shell.show_merge(path, window, cx);
                    }
                });
            }
            if let Some(needle) = env("LOOMFOX_SCREENSHOT_PROFILE") {
                let _ = window.update(cx, |shell, window, cx| shell.show_profile(&needle, window, cx));
            }
            // `fern` opens Fern's Bot profile card; `sheet:fern` its full profile sheet.
            if let Some(spec) = env("LOOMFOX_SCREENSHOT_BOT_CARD") {
                let (how, needle) = spec.split_once(':').unwrap_or(("", spec.as_str()));
                let (how, needle) = (how.to_string(), needle.to_string());
                let _ = window.update(cx, |shell, window, cx| shell.show_bot_card(&needle, how == "sheet", &how, window, cx));
            }
            // code-right: the right panel's tab, Review changes, a diff tab from Source control.
            if let Some(tab) = env("LOOMFOX_SCREENSHOT_RIGHT_TAB").and_then(|tab| tab.parse().ok()) {
                let _ = window.update(cx, |shell, window, cx| shell.show_right_tab(tab, None, false, window, cx));
            }
            if let Some(spec) = env("LOOMFOX_SCREENSHOT_REVIEW") {
                // `file` opens a diff tab at it; `full` (or `full:file`) turns Review changes on.
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let (kind, file) = spec.split_once(':').map_or((spec.as_str(), None), |(kind, file)| (kind, Some(file.to_string())));
                let full = kind == "full";
                let _ = window.update(cx, |shell, window, cx| shell.show_right_tab(2, file, full, window, cx));
            }
            if let Some(text) = typed {
                let _ = window.update(cx, |shell, _, cx| shell.type_into_active(&text, cx));
            }
            if env("LOOMFOX_SCREENSHOT_NEW_TASK").is_some() {
                let _ = window.update(cx, |shell, window, cx| shell.show_new_task(window, cx));
            }
            if let Some(fox) = env("LOOMFOX_SCREENSHOT_NEW_TASK_FOR") {
                let _ = window.update(cx, |shell, window, cx| shell.show_new_task_for(&fox, window, cx));
            }
            if env("LOOMFOX_SCREENSHOT_NEW_PROJECT").is_some() {
                let _ = window.update(cx, |shell, window, cx| shell.show_new_project(window, cx));
            }
            if env("LOOMFOX_SCREENSHOT_PICK_FOLDER").is_some() && env("LOOMFOX_SCREENSHOT_ADD_FOLDER").is_some() {
                let _ = window.update(cx, |shell, window, cx| shell.show_add_folder(window, cx));
            }
            if let Some(ix) = env("LOOMFOX_SCREENSHOT_MOVE_DOWN").and_then(|ix| ix.parse().ok()) {
                let _ = window.update(cx, |shell, _, cx| shell.move_project_down(ix, cx));
            }
            if let Some(ix) = env("LOOMFOX_SCREENSHOT_RENAME_PROJECT").and_then(|ix| ix.parse().ok()) {
                let _ = window.update(cx, |shell, window, cx| shell.show_project_settings(ix, window, cx));
            }
            if let Some(ix) = env("LOOMFOX_SCREENSHOT_REMOVE_PROJECT").and_then(|ix| ix.parse().ok()) {
                let _ = window.update(cx, |shell, window, cx| shell.show_remove_project(ix, window, cx));
            }
            if let Some(ix) = env("LOOMFOX_SCREENSHOT_PROJECT_MENU").and_then(|ix| ix.parse().ok()) {
                let _ = window.update(cx, |shell, _, cx| shell.show_project_menu(ix, cx));
            }
            // code-left: Clone from GitHub, joining group N ("none" for no group).
            // code-left: New empty project (in group N, "-" for none) and New group.
            if let Some(group) = env("LOOMFOX_SCREENSHOT_EMPTY_PROJECT") {
                let group = group.parse().ok();
                let _ = window.update(cx, |shell, window, cx| shell.open_empty_project(group, window, cx));
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if env("LOOMFOX_SCREENSHOT_NEW_GROUP").is_some() {
                let _ = window.update(cx, |shell, window, cx| shell.open_new_group(window, cx));
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if let Some(group) = env("LOOMFOX_SCREENSHOT_CLONE_GITHUB") {
                let group = group.parse().ok();
                let _ = window.update(cx, |shell, window, cx| shell.open_clone_github(group, window, cx));
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            // code-left: a clone mid-way, "group|url|git progress line" (group "-" for none).
            if let Some(cloning) = env("LOOMFOX_SCREENSHOT_CLONING") {
                let mut parts = cloning.splitn(3, '|');
                let group = parts.next().and_then(|group| group.parse().ok());
                let (url, line) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
                let _ = window.update(cx, |shell, window, cx| shell.show_cloning(&url, &line, group, window, cx));
            }
            if env("LOOMFOX_SCREENSHOT_HIRE").is_some() {
                let _ = window.update(cx, |shell, window, cx| shell.show_hire_filled(window, cx));
            }
            if let Some(new_fox) = env("LOOMFOX_SCREENSHOT_NEW_FOX") {
                let name = (new_fox != "1").then_some(new_fox);
                let _ = window.update(cx, |shell, window, cx| shell.show_new_fox(name.as_deref(), window, cx));
                if env("LOOMFOX_SCREENSHOT_REPORTS").is_some() {
                    // The menu anchors to its trigger, which needs the dialog drawn first.
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let _ = window.update(cx, |shell, _, cx| shell.show_reports_menu(cx));
                    cx.background_executor().timer(Duration::from_millis(800)).await;
                }
                if name.is_some() {
                    cx.background_executor().timer(Duration::from_millis(2500)).await;
                }
            }
            // Files dropped on the focused terminal, comma-separated.
            if let Some(paths) = env("LOOMFOX_SCREENSHOT_DROP") {
                let paths: Vec<std::path::PathBuf> = paths.split(',').map(Into::into).collect();
                let _ = window.update(cx, |shell, _, cx| shell.drop_on_terminal(&paths, cx));
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if let Some(path) = env("LOOMFOX_SCREENSHOT_OPEN") {
                let _ = window.update(cx, |shell, window, cx| shell.open_file_tab(path.into(), window, cx));
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if let Some(kind) = env("LOOMFOX_SCREENSHOT_NEW_TAB") {
                let kind = match kind.as_str() {
                    "browser" => crate::shell::NewTabKind::Browser,
                    "markdown" => crate::shell::NewTabKind::Markdown,
                    _ => crate::shell::NewTabKind::Mobile,
                };
                let _ = window.update(cx, |shell, window, cx| shell.open_kind(kind, window, cx));
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if let Some(keys) = env("LOOMFOX_SCREENSHOT_KEYS") {
                for key in keys.split(',').map(|key| key.trim().to_string()).collect::<Vec<_>>() {
                    let parsed = gpui::Keystroke::parse(key.clone().leak()).map_err(|error| error.to_string());
                    // Through the plain window handle: the key's action updates the Shell itself.
                    let any: gpui::AnyWindowHandle = window.into();
                    let _ = any.update(cx, |_, window, cx| match parsed {
                        Ok(keystroke) => {
                            let handled = window.dispatch_keystroke(keystroke, cx);
                            eprintln!("loomfox: pressed {key}: handled={handled}");
                        },
                        Err(error) => eprintln!("loomfox: bad key {key}: {error}"),
                    });
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                }
                let _ = window.update(cx, |shell, _, cx| eprintln!("loomfox: tabs {:?}", shell.tab_summary(cx)));
            }
            if let Some(find) = env("LOOMFOX_SCREENSHOT_FIND_COMPANY") {
                let query = (find != "1").then_some(find);
                let _ = window.update(cx, |shell, window, cx| shell.show_find_company(query.as_deref(), window, cx));
            }
            if let Some(menu) = env("LOOMFOX_SCREENSHOT_MENU") {
                let query = (menu != "1").then_some(menu);
                let _ = window.update(cx, |shell, window, cx| shell.show_menu(query.as_deref(), window, cx));
                if let Some(id) = env("LOOMFOX_SCREENSHOT_SUBMENU") {
                    let _ = window.update(cx, |shell, _, cx| shell.show_submenu(&id, cx));
                }
            }
            if let Some(query) = env("LOOMFOX_SCREENSHOT_COMPANY_FIND") {
                let query = if query == "1" { String::new() } else { query };
                let _ = window.update(cx, |shell, window, cx| shell.show_company_find(&query, window, cx));
                // The search reads the company off the UI thread.
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            if let Some(needle) = env("LOOMFOX_SCREENSHOT_DEVICE") {
                let mut chosen = None;
                for _ in 0..40 {
                    chosen = window.update(cx, |shell, _, cx| shell.choose_device(&needle, cx)).ok().flatten();
                    if chosen.is_some() {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(250)).await;
                }
                eprintln!("loomfox: device {chosen:?}");
                // Booting takes a while; then a few frames.
                let wait: u64 = env("LOOMFOX_SCREENSHOT_DEVICE_WAIT").and_then(|ms| ms.parse().ok()).unwrap_or(30_000);
                cx.background_executor().timer(Duration::from_millis(wait)).await;
            }
            if let Some(spec) = env("LOOMFOX_SCREENSHOT_SIM_BOT") {
                crate::shell::organisms::simulator_bridge::screenshot_bot(window, &spec, cx).await;
            }
            if env("LOOMFOX_SCREENSHOT_AGENTS").is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.show_agent_settings(cx));
            }
            match env("LOOMFOX_SCREENSHOT_SETUP").as_deref() {
                Some("settings") => {
                    let _ = window.update(cx, |shell, _, cx| shell.show_setup_settings(cx));
                },
                Some("general") => {
                    let _ = window.update(cx, |shell, window, cx| shell.show_general_settings(window, cx));
                },
                Some(name) if name.starts_with("project:") => {
                    let _ = window.update(cx, |shell, window, cx| shell.show_settings_named(name, window, cx));
                },
                Some(part @ ("cloud:signin" | "cloud:code" | "cloud:wrong")) => {
                    let part = part.trim_start_matches("cloud:").to_string();
                    let _ = window.update(cx, |shell, window, cx| shell.show_cloud_screenshot("row", window, cx));
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                    let _ = window.update(cx, |shell, window, cx| shell.show_cloud_sign_in_screenshot(&part, window, cx));
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                },
                Some(part @ ("computers" | "cloud" | "cloud:cancel")) => {
                    let part = part.split(':').nth(1).unwrap_or(if part == "cloud" { "details" } else { "row" }).to_string();
                    let _ = window.update(cx, |shell, window, cx| shell.show_cloud_screenshot(&part, window, cx));
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                },
                Some(name @ ("access" | "notifications" | "connectors" | "connectors:agents")) => {
                    let _ = window.update(cx, |shell, window, cx| shell.show_settings_named(name, window, cx));
                    // The checkup reads off the UI thread first.
                    cx.background_executor().timer(Duration::from_millis(800)).await;
                },
                Some("phone") => {
                    let _ = window.update(cx, |shell, window, cx| shell.show_phone_setup(window, cx));
                    // The helper is read off the UI thread first.
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                },
                Some(step) if step.parse::<usize>().is_ok() => {
                    let step = step.parse().unwrap_or(0);
                    let _ = window.update(cx, |shell, window, cx| shell.show_setup(step, window, cx));
                },
                _ => {},
            }
            if let Some(name) = env("LOOMFOX_SCREENSHOT_NEW_GLOBE") {
                let _ = window.update(cx, |shell, window, cx| shell.show_new_globe(&name, window, cx));
            }
            if let Some(fox) = env("LOOMFOX_SCREENSHOT_SKILLS") {
                let _ = window.update(cx, |shell, window, cx| shell.show_skills_sheet(&fox, window, cx));
            }
            if let Some(page) = env("LOOMFOX_SCREENSHOT_PAGE") {
                let _ = window.update(cx, |shell, window, cx| shell.show_company_page(&page, window, cx));
                // Pages that read the disk (a task's chat and runs) need a moment.
                cx.background_executor().timer(Duration::from_millis(600)).await;
            }
            // `LOOMFOX_SCREENSHOT_EXPORT_TO=out.png` draws the shown design's first ready version
            // (or the one selected) with WebKit, as Export does, and writes it there: the real
            // drawing, with no save dialog and no clipboard.
            if let Some(out) = env("LOOMFOX_SCREENSHOT_EXPORT_TO") {
                let _ = window.update(cx, |shell, _, cx| shell.ds_screenshot_export(std::path::PathBuf::from(out), cx));
                cx.background_executor().timer(Duration::from_millis(4000)).await;
            }
            if let Some(fox) = env("LOOMFOX_SCREENSHOT_WORKER") {
                let _ = window.update(cx, |shell, window, cx| shell.show_worker_settings(&fox, window, cx));
            }
            if let Some(y) = env("LOOMFOX_SCREENSHOT_SCROLL").and_then(|y| y.parse::<f32>().ok()) {
                // After a first frame, so the page knows how tall it is.
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let _ = window.update(cx, |shell, _, cx| shell.scroll_settings(y, cx));
            }
            let bottom = env("LOOMFOX_SCREENSHOT_CHAT_BOTTOM");
            if bottom.as_deref().is_some_and(|when| when != "after") {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_chat_bottom(cx));
                redraw(window, cx);
                cx.background_executor().timer(Duration::from_millis(300)).await;
            }
            if let Some(post) = env("LOOMFOX_SCREENSHOT_THREAD") {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_thread(post, cx));
                redraw(window, cx);
                cx.background_executor().timer(Duration::from_millis(300)).await;
            }
            if let Some(count) = env("LOOMFOX_SCREENSHOT_TOASTS").and_then(|count| count.parse().ok()) {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_toasts(count, cx));
            }
            // The box of the page shown: its text and its held files (the old TASK_FILES too), put there before the clicks so Send can send them.
            let (words, held) = (env("LOOMFOX_SCREENSHOT_COMPOSER"), env("LOOMFOX_SCREENSHOT_COMPOSER_FILES").or_else(|| env("LOOMFOX_SCREENSHOT_TASK_FILES")));
            if words.is_some() || held.is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_composer(words.as_deref(), held.as_deref(), cx));
            }
            let mut failed = false;
            if let Some(steps) = env("LOOMFOX_SCREENSHOT_CLICKS") {
                failed = !clicks(window, &steps, cx).await;
            }
            if let Some(count) = env("LOOMFOX_SCREENSHOT_MAIL_WAITS").and_then(|count| count.parse().ok()) {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_mail_waits(count, cx));
            }
            if let Some(spec) = env("LOOMFOX_SCREENSHOT_TASK_SENT") {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_task_sent(&spec, cx));
            }
            if env("LOOMFOX_SCREENSHOT_DM_BUSY").is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_dm_busy(cx));
            }
            let (waking, pending) = (env("LOOMFOX_SCREENSHOT_WAKING"), env("LOOMFOX_SCREENSHOT_PENDING"));
            if waking.is_some() || pending.is_some() {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_chat_states(waking.as_deref(), pending.as_deref(), cx));
            }
            // Session polling and typed output need a moment.
            cx.background_executor().timer(Duration::from_millis(2000)).await;
            if bottom.as_deref() == Some("after") {
                let _ = window.update(cx, |shell, _, cx| shell.screenshot_chat_bottom(cx));
                redraw(window, cx);
                cx.background_executor().timer(Duration::from_millis(300)).await;
            }
            // Twice, so animations started by the first frame have finished in the second.
            redraw(window, cx);
            cx.background_executor().timer(Duration::from_millis(400)).await;
            redraw(window, cx);
            match window.update(cx, |_, window, _| window.render_to_image()) {
                Ok(Ok(image)) => match image.save(&out) {
                    Ok(()) => eprintln!("loomfox: saved {}", out.to_string_lossy()),
                    Err(error) => eprintln!("loomfox: failed to save screenshot: {error}"),
                },
                Ok(Err(error)) => eprintln!("loomfox: failed to render screenshot: {error:#}"),
                Err(error) => eprintln!("loomfox: window gone: {error:#}"),
            }
            if failed {
                eprintln!("loomfox: some expectations failed");
                std::process::exit(2);
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
}

/// Tests stand in for the app, which vouches for what it writes as you or Loomfox; set before
/// any test runs, so none depends on another having run first.
#[cfg(test)]
#[ctor::ctor(unsafe)]
fn vouch_in_tests() {
    loomfox_core::channel::vouch_for_own_posts();
}

#[cfg(test)]
mod testenv {
    #[test]
    fn tests_never_use_your_home_folder() {
        loomfox_testenv::assert_temporary([crate::ui_state::state_dir(), crate::host::dir(), crate::host::data_root(), crate::host::shims::dir(), loomfox_core::platform::state_dir()]);
    }
}
