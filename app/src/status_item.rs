//! The fox in the macOS menu bar (an `NSStatusItem`, through the `tray-icon` crate). Its menu is
//! a [`FoxMenu`]: the globe (a submenu switches it), what needs you, the bots at work company by
//! company (or, on a quiet day, what each finished today and the notification switches), today's
//! spend, and the commands. Quit leaves the session host running, so agents keep working and
//! come back with the window; a session the host lost comes back as its row, resuming when
//! opened.
//!
//! A click goes back to the Shell as a [`FoxCommand`], so the menu bar's handlers there do the
//! work and the two menus can't drift apart. The icon is a template image, so macOS draws it
//! light or dark to suit the bar; the Needs you count is the item's title. View › Show in Menu
//! Bar hides it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use gpui::{App, AnyWindowHandle};
use objc2::rc::Retained;
use objc2_app_kit::{NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName};
use objc2_foundation::{NSAttributedString, NSMutableAttributedString, NSRange, NSString};
use tray_icon::menu::accelerator::Accelerator;
use tray_icon::menu::{
    CheckMenuItem, Icon as MenuIcon, IconMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem,
    Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::fox_menu::{Entry, FoxCommand, FoxMenu};

/// The 18-point fox, black on transparent, at 2x.
const TEMPLATE: &[u8] = include_bytes!("../assets/icon/MenuBarTemplate@2x.png");

/// A portrait in a row: 18 points, at 2x.
const PORTRAIT_PX: u32 = 36;

struct StatusItem {
    tray: TrayIcon,
    /// What the menu was built from, so it is rebuilt only when that changed.
    shown: Option<FoxMenu>,
    visible: bool,
    /// What each item does, by its id.
    commands: HashMap<String, FoxCommand>,
    /// Portraits made small and round, by file.
    portraits: HashMap<PathBuf, Option<MenuIcon>>,
}

thread_local! {
    // The status item lives on the main thread, like the rest of AppKit.
    static ITEM: RefCell<Option<StatusItem>> = const { RefCell::new(None) };
}

/// The text beside the icon: the count when something needs you, else nothing.
fn title(needs: usize) -> Option<String> {
    (needs > 0).then(|| needs.to_string())
}

/// Puts the fox in the menu bar (shown or not as `visible` says) and handles its menu.
/// `open_window` makes the window when there is none. The menu fills in on the first [`sync`].
pub fn install(visible: bool, open_window: fn(&mut App) -> AnyWindowHandle, cx: &mut App) {
    let icon = match image::load_from_memory(TEMPLATE) {
        Ok(image) => {
            let image = image.into_rgba8();
            let (width, height) = image.dimensions();
            Icon::from_rgba_with_scale(image.into_raw(), width, height, 2.0)
        },
        Err(error) => {
            eprintln!("loomfox: menu bar icon: {error}");
            return;
        },
    };
    let mut commands = HashMap::new();
    let menu = build(&FoxMenu::default(), &mut commands, &mut HashMap::new());
    let tray = icon.map_err(|error| error.to_string()).and_then(|icon| {
        TrayIconBuilder::new()
            .with_id("loomfox")
            .with_icon_templated(icon)
            .with_tooltip("Loomfox")
            .with_menu(Box::new(menu))
            .build()
            .map_err(|error| error.to_string())
    });
    let tray = match tray {
        Ok(tray) => tray,
        Err(error) => {
            eprintln!("loomfox: menu bar icon: {error}");
            return;
        },
    };
    let _ = tray.set_visible(visible);
    ITEM.with(|item| {
        *item.borrow_mut() = Some(StatusItem { tray, shown: None, visible, commands, portraits: HashMap::new() })
    });

    // Clicks arrive on AppKit's thread; they are handled on the app's, one at a time.
    let (send, receive) = async_channel::unbounded::<MenuId>();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let _ = send.try_send(event.id);
    })));
    cx.spawn(async move |cx| {
        while let Ok(id) = receive.recv().await {
            let command = ITEM.with(|item| item.borrow().as_ref().and_then(|item| item.commands.get(&id.0).cloned()));
            let Some(command) = command else { continue };
            cx.update(|cx| choose(command, open_window, cx));
        }
    })
    .detach();
}

fn choose(command: FoxCommand, open_window: fn(&mut App) -> AnyWindowHandle, cx: &mut App) {
    if command == FoxCommand::Quit {
        cx.quit();
        return;
    }
    let window = cx.windows().into_iter().next().unwrap_or_else(|| open_window(cx));
    cx.activate(true);
    let _ = window.update(cx, |view, window, cx| {
        window.activate_window();
        if let Ok(shell) = view.downcast::<crate::shell::Shell>() {
            crate::shell::Shell::focus_if_unfocused(&shell, window, cx);
            shell.update(cx, |shell, cx| shell.fox_menu_command(command, window, cx));
        }
    });
}

/// Shows the menu and, beside the icon, how many things need you; and the icon or not. Does
/// nothing until something changed.
pub fn sync(menu: Option<&FoxMenu>, visible: bool) {
    ITEM.with(|item| {
        let mut item = item.borrow_mut();
        let Some(item) = item.as_mut() else { return };
        if item.visible != visible {
            let _ = item.tray.set_visible(visible);
            item.visible = visible;
        }
        let Some(menu) = menu else { return };
        if item.shown.as_ref() == Some(menu) {
            return;
        }
        let mut commands = HashMap::new();
        let built = build(menu, &mut commands, &mut item.portraits);
        item.tray.set_menu(Some(Box::new(built)));
        item.tray.set_title(title(menu.badge));
        item.commands = commands;
        item.shown = Some(menu.clone());
    });
}

/// The menu for `menu`, as [`crate::fox_menu::layout`] places it, filling `commands` with what
/// each item does.
fn build(
    menu: &FoxMenu,
    commands: &mut HashMap<String, FoxCommand>,
    portraits: &mut HashMap<PathBuf, Option<MenuIcon>>,
) -> Menu {
    let items = draw(&crate::fox_menu::layout(menu), commands, portraits);
    let menu = Menu::new();
    let refs: Vec<&dyn IsMenuItem> = items.iter().map(|item| item.as_ref()).collect();
    if let Err(error) = menu.append_items(&refs) {
        eprintln!("loomfox: menu bar icon: {error}");
    }
    menu
}

fn draw(
    entries: &[Entry],
    commands: &mut HashMap<String, FoxCommand>,
    portraits: &mut HashMap<PathBuf, Option<MenuIcon>>,
) -> Vec<Box<dyn IsMenuItem>> {
    let mut out: Vec<Box<dyn IsMenuItem>> = Vec::new();
    for entry in entries {
        match entry {
            Entry::Separator => out.push(Box::new(PredefinedMenuItem::separator())),
            // Greyed out, as macOS draws a menu's headings.
            Entry::Header(text) => out.push(Box::new(MenuItem::new(text, false, None))),
            Entry::Submenu { text, entries } => {
                let items = draw(entries, commands, portraits);
                let refs: Vec<&dyn IsMenuItem> = items.iter().map(|item| item.as_ref()).collect();
                let submenu = Submenu::with_id_and_items(format!("sub-{text}"), text, true, &refs)
                    .unwrap_or_else(|_| Submenu::new(text, true));
                out.push(Box::new(submenu));
            },
            Entry::Item(item) => {
                if let Some(command) = &item.command {
                    commands.insert(item.id.clone(), command.clone());
                }
                let keys = item.keys.as_deref().and_then(|keys| Accelerator::from_str(keys).ok());
                let title = item.line.as_deref().map(|line| two_lines(&item.text, line));
                if let Some(checked) = item.checked {
                    out.push(Box::new(CheckMenuItem::with_id(&item.id, &item.text, item.enabled, checked, keys)));
                } else if let Some(path) = &item.portrait {
                    let row = IconMenuItem::with_id(&item.id, &item.text, item.enabled, portrait(path, portraits), keys);
                    row.set_attributed_title(title.as_deref());
                    out.push(Box::new(row));
                } else {
                    let plain = MenuItem::with_id(&item.id, &item.text, item.enabled, keys);
                    plain.set_attributed_title(title.as_deref());
                    out.push(Box::new(plain));
                }
            },
        }
    }
    out
}

/// A row's title over a smaller, dimmer second line, as the menu's own fonts.
fn two_lines(title: &str, line: &str) -> Retained<NSAttributedString> {
    let text = NSString::from_str(&format!("{title}\n{line}"));
    let whole = NSMutableAttributedString::from_nsstring(&text);
    let title_len = title.encode_utf16().count();
    let line_len = line.encode_utf16().count();
    // SAFETY: the attribute names are AppKit's constants and the values the types they take;
    // both ranges lie inside the string.
    unsafe {
        let font = NSFont::menuFontOfSize(0.0);
        whole.addAttribute_value_range(NSFontAttributeName, &font, NSRange::new(0, title_len));
        let small = NSFont::systemFontOfSize(NSFont::smallSystemFontSize());
        let range = NSRange::new(title_len + 1, line_len);
        whole.addAttribute_value_range(NSFontAttributeName, &small, range);
        whole.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::secondaryLabelColor(), range);
    }
    Retained::into_super(whole)
}

/// The portrait at `path` as an 18-point circle, made once.
fn portrait(path: &Path, cache: &mut HashMap<PathBuf, Option<MenuIcon>>) -> Option<MenuIcon> {
    cache.entry(path.to_path_buf()).or_insert_with(|| round_portrait(path)).clone()
}

fn round_portrait(path: &Path) -> Option<MenuIcon> {
    let bytes = std::fs::read(path).ok()?;
    let image = image::load_from_memory(&bytes).ok()?;
    let mut small = image.resize_to_fill(PORTRAIT_PX, PORTRAIT_PX, image::imageops::FilterType::Lanczos3).into_rgba8();
    circle(&mut small);
    MenuIcon::from_rgba(small.into_raw(), PORTRAIT_PX, PORTRAIT_PX).ok()
}

/// Clears what lies outside the inscribed circle, with a soft one-pixel edge.
fn circle(image: &mut image::RgbaImage) {
    let size = image.width() as f32;
    let center = size / 2.0;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let dx = x as f32 + 0.5 - center;
        let dy = y as f32 + 0.5 - center;
        let inside = (center - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
        pixel[3] = (pixel[3] as f32 * inside).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_shows_only_when_something_needs_you() {
        assert_eq!(title(0), None);
        assert_eq!(title(12).as_deref(), Some("12"));
    }

    #[test]
    fn the_layout_s_shortcuts_parse() {
        for keys in ["Alt+Cmd+1", "Alt+Cmd+F", "Cmd+K", "Cmd+Comma", "Alt+Cmd+P", "Cmd+O"] {
            assert!(Accelerator::from_str(keys).is_ok(), "{keys}");
        }
    }

    #[test]
    fn portraits_are_cut_to_a_circle() {
        let mut image = image::RgbaImage::from_pixel(PORTRAIT_PX, PORTRAIT_PX, image::Rgba([200, 100, 50, 255]));
        circle(&mut image);
        assert_eq!(image.get_pixel(0, 0)[3], 0, "corners are clear");
        assert_eq!(image.get_pixel(PORTRAIT_PX / 2, PORTRAIT_PX / 2)[3], 255, "the middle stays");
    }

    #[test]
    fn the_template_is_an_18_point_image_at_2x() {
        let image = image::load_from_memory(TEMPLATE).unwrap().into_rgba8();
        assert_eq!(image.height(), 36);
        assert!(image.pixels().all(|pixel| pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0), "black only, so macOS can tint it");
        assert!(image.pixels().any(|pixel| pixel[3] == 255));
    }
}
