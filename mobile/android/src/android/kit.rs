//! Shared pieces of the hyuskui Android components: Material 3 color roles, the type scale, Material
//! Symbols icons and the grouped-list shapes. The touch handling they build on (springs, drags, safe
//! areas) lives in `crate::touch`, re-exported here.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, rgb, App, ElementId, FocusHandle, FontWeight, Global, Hsla, KeyDownEvent, Pixels,
    SharedString, Window,
};

use crate::theme::{ActiveTheme, Theme};

pub use crate::touch::*;

/// The Material 3 color roles the Android components draw with. The defaults are hyuskui's neutral
/// (monochrome) look. To follow the phone's wallpaper colors, or any other scheme, build your own
/// and install it with [`set_colors`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,
    pub secondary: Hsla,
    pub on_secondary: Hsla,
    pub secondary_container: Hsla,
    pub on_secondary_container: Hsla,
    pub error: Hsla,
    pub on_error: Hsla,
    pub surface: Hsla,
    pub on_surface: Hsla,
    pub on_surface_variant: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
    pub inverse_surface: Hsla,
    pub inverse_on_surface: Hsla,
    pub surface_container_low: Hsla,
    pub surface_container: Hsla,
    pub surface_container_high: Hsla,
    pub surface_container_highest: Hsla,
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

impl Colors {
    /// hyuskui's neutral light scheme.
    pub fn light() -> Self {
        Self {
            primary: hex(0x000000),
            on_primary: hex(0xe2e2e2),
            primary_container: hex(0x3b3b3b),
            on_primary_container: hex(0xffffff),
            secondary: hex(0x5f5e5f),
            on_secondary: hex(0xffffff),
            secondary_container: hex(0xd4d4d4),
            on_secondary_container: hex(0x1b1b1b),
            error: hex(0xb3261e),
            on_error: hex(0xffffff),
            surface: hex(0xf9f9f9),
            on_surface: hex(0x1b1b1b),
            on_surface_variant: hex(0x474747),
            outline: hex(0x777777),
            outline_variant: hex(0xc6c6c6),
            inverse_surface: hex(0x303030),
            inverse_on_surface: hex(0xf1f1f1),
            surface_container_low: hex(0xf3f3f3),
            surface_container: hex(0xeeeeee),
            surface_container_high: hex(0xe8e8e8),
            surface_container_highest: hex(0xe2e2e2),
        }
    }

    /// Loomfox's dark scheme, from the brandbook and the Mobile v1 boards: night surface,
    /// near-black containers, chalk text and fox orange as the primary.
    pub fn dark() -> Self {
        Self {
            primary: hex(0xff9a4b),
            on_primary: hex(0x160c04),
            primary_container: hex(0x3a2412),
            on_primary_container: hex(0xffc28c),
            secondary: hex(0xc9c8cc),
            on_secondary: hex(0x0b0b0c),
            // The selected tab's pill: fox orange on a dark orange tint, as the boards' tab bar.
            secondary_container: hex(0x2b1e14),
            on_secondary_container: hex(0xff9a4b),
            error: hex(0xf26d6d),
            on_error: hex(0x160c04),
            // Rows and cards (the boards' #141416) sit on the page (surface_container, #0B0B0C).
            surface: hex(0x141416),
            on_surface: hex(0xf6f5f4),
            on_surface_variant: hex(0xaaa9ad),
            outline: hex(0x8e8d91),
            outline_variant: hex(0x232326),
            inverse_surface: hex(0xf6f5f4),
            inverse_on_surface: hex(0x0b0b0c),
            surface_container_low: hex(0x0b0b0c),
            surface_container: hex(0x0b0b0c),
            surface_container_high: hex(0x161618),
            surface_container_highest: hex(0x1c1c1f),
        }
    }

    /// A color with a state layer of `layer` at `opacity` on top, as Material draws hover (8%),
    /// pressed and focus (10%).
    pub fn layered(base: Hsla, layer: Hsla, opacity: f32) -> Hsla {
        base.blend(layer.opacity(opacity))
    }
}

struct InstalledColors {
    light: Colors,
    dark: Colors,
}

impl Global for InstalledColors {}

/// Replaces the light and dark color schemes every Android component draws with, for example with
/// the phone's wallpaper colors. Call `cx.refresh_windows()` afterwards if windows are open.
pub fn set_colors(light: Colors, dark: Colors, cx: &mut App) {
    cx.set_global(InstalledColors { light, dark });
}

/// The scheme to draw with now: dark when the hyuskui theme is dark.
pub fn colors(cx: &App) -> Colors {
    let dark = is_dark(cx.theme());
    match cx.try_global::<InstalledColors>() {
        Some(installed) if dark => installed.dark,
        Some(installed) => installed.light,
        None if dark => Colors::dark(),
        None => Colors::light(),
    }
}

pub fn is_dark(theme: &Theme) -> bool {
    theme.background.l < 0.5
}

/// Material 3 type scale: (size, line height) in dp. Text is Inter, Loomfox's UI font.
pub mod text {
    pub const FONT: &str = "Inter";
    pub const DISPLAY_SMALL: (f32, f32) = (36.0, 44.0);
    /// The time picker's hour and minute.
    pub const DISPLAY_LARGE: (f32, f32) = (57.0, 64.0);
    /// The date picker's chosen date.
    pub const HEADLINE_LARGE: (f32, f32) = (32.0, 40.0);
    pub const HEADLINE_MEDIUM: (f32, f32) = (28.0, 36.0);
    pub const HEADLINE_SMALL: (f32, f32) = (24.0, 32.0);
    pub const TITLE_LARGE: (f32, f32) = (22.0, 28.0);
    /// Medium weight.
    pub const TITLE_MEDIUM: (f32, f32) = (16.0, 24.0);
    /// Medium weight.
    pub const TITLE_SMALL: (f32, f32) = (14.0, 20.0);
    pub const BODY_LARGE: (f32, f32) = (16.0, 24.0);
    pub const BODY_MEDIUM: (f32, f32) = (14.0, 20.0);
    pub const BODY_SMALL: (f32, f32) = (12.0, 16.0);
    /// Medium weight.
    pub const LABEL_LARGE: (f32, f32) = (14.0, 20.0);
    /// Medium weight.
    pub const LABEL_MEDIUM: (f32, f32) = (12.0, 16.0);
    /// Medium weight.
    pub const LABEL_SMALL: (f32, f32) = (11.0, 16.0);
}

/// Sets a [`text`] style's size and line height on an element.
pub trait TypeScale: gpui::Styled + Sized {
    fn type_scale(self, (size, line_height): (f32, f32)) -> Self {
        self.text_size(px(size)).line_height(px(line_height))
    }
}

impl<E: gpui::Styled> TypeScale for E {}

/// Keyboard focus for a modal surface, so it hears the system Back button (Escape on a keyboard)
/// before anything else. Takes focus each time `open` turns true, and hands it back to whatever
/// had it (such as a sheet under a dialog) when `open` turns false. Pair it with [`on_back`].
pub fn modal_focus(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> FocusHandle {
    struct ModalFocus {
        focus: FocusHandle,
        open: bool,
        previous: Option<FocusHandle>,
    }
    let state = window.use_keyed_state(id.into(), cx, |_, cx| ModalFocus {
        focus: cx.focus_handle(),
        open: false,
        previous: None,
    });
    let focus = state.read(cx).focus.clone();
    let was_open = state.read(cx).open;
    if open && !was_open {
        let previous = window.focused(cx).filter(|previous| previous != &focus);
        state.update(cx, |state, _| {
            state.open = true;
            state.previous = previous;
        });
        let focus = focus.clone();
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
    } else if !open && was_open {
        let previous = state.update(cx, |state, _| {
            state.open = false;
            state.previous.take()
        });
        if focus.contains_focused(window, cx) {
            window.defer(cx, move |window, cx| match previous {
                Some(previous) => window.focus(&previous, cx),
                None => window.blur(cx),
            });
        }
    }
    focus
}

/// Catches Back (Escape on a keyboard) while `element` or something in it has focus, so Back
/// doesn't leave the app, and calls `handler` if there is one.
pub fn on_back<E: InteractiveElement>(element: E, handler: Option<Rc<dyn Fn(&mut Window, &mut App)>>) -> E {
    element.on_key_down(move |event: &KeyDownEvent, window, cx| {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            if let Some(handler) = handler.as_ref() {
                handler(window, cx);
            }
        }
    })
}

/// A text button: a label in a 40dp pill inside a 48dp touch target, with a hover and press layer
/// in the label's color.
pub fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    color: Hsla,
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
    let label: SharedString = label.into();
    crate::probe::say(&label);
    let id: ElementId = id.into();
    let probe = crate::probe::target(|| format!("{id}:{label}"));
    div()
        .relative()
        .children(probe)
        .id(id)
        .flex_none()
        .h(px(40.0))
        .my(px(4.0))
        .px(px(12.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .type_scale(text::LABEL_LARGE)
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .hover(|s| s.bg(color.opacity(0.08)))
        .active(|s| s.bg(color.opacity(0.10)))
        .child(label)
        .on_click(move |_, window, cx| handler(window, cx))
}

/// Material's minimum touch target.
pub const MIN_TOUCH: f32 = 48.0;

/// The dimming behind sheets and dialogs: black at 32%.
pub fn scrim(progress: f32) -> Hsla {
    gpui::black().opacity(0.32 * progress.clamp(0.0, 1.0))
}

/// Material's level 2 shadow, for menus and rich tooltips: a tight key shadow and a soft ambient one.
pub fn elevation_2() -> Vec<gpui::BoxShadow> {
    let shadow = |alpha: f32, y: f32, blur: f32| gpui::BoxShadow {
        color: gpui::black().opacity(alpha),
        offset: gpui::point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    };
    vec![shadow(0.30, 1.0, 2.0), shadow(0.15, 2.0, 6.0)]
}

/// Grouped-list shapes (Material 3 Expressive): large corners outside a group, small ones between
/// its rows, and a 2dp gap that shows the page through.
pub mod shape {
    pub const GROUP_RADIUS: f32 = 20.0;
    pub const ROW_RADIUS: f32 = 4.0;
    /// Rows morph to this while pressed or focused, and a selected row keeps it.
    pub const ROW_PRESSED_RADIUS: f32 = 16.0;
    pub const ROW_GAP: f32 = 2.0;
    pub const SHEET_RADIUS: f32 = 28.0;
    pub const DIALOG_RADIUS: f32 = 28.0;
}

/// The corners of row `index` of `count` in a group: top-left, top-right, bottom-right, bottom-left.
pub fn group_corners(index: usize, count: usize, inner: f32) -> [Pixels; 4] {
    let first = index == 0;
    let last = index + 1 == count;
    let top = if first { shape::GROUP_RADIUS } else { inner };
    let bottom = if last { shape::GROUP_RADIUS } else { inner };
    [px(top), px(top), px(bottom), px(bottom)]
}

/// Material Symbols (Outlined, weight 400, 24dp), filled where the name ends in `_FILLED`.
/// Draw them with `crate::icons::icon(...)`. Material Symbols are Apache-2.0 licensed by Google.
pub mod symbols {
    macro_rules! symbols {
        ($($name:ident => $path:literal,)*) => {
            $(pub const $name: &[u8] = concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path fill="black" d=""#,
                $path,
                r#""/></svg>"#
            ).as_bytes();)*
        };
    }

    symbols! {
    ARROW_BACK => "m313-440 224 224-57 56-320-320 320-320 57 56-224 224h487v80H313Z",
    SEARCH => "M784-120 532-372q-30 24-69 38t-83 14q-109 0-184.5-75.5T120-580q0-109 75.5-184.5T380-840q109 0 184.5 75.5T640-580q0 44-14 83t-38 69l252 252-56 56ZM380-400q75 0 127.5-52.5T560-580q0-75-52.5-127.5T380-760q-75 0-127.5 52.5T200-580q0 75 52.5 127.5T380-400Z",
    WIFI => "M480-120q-42 0-71-29t-29-71q0-42 29-71t71-29q42 0 71 29t29 71q0 42-29 71t-71 29ZM254-346l-84-86q59-59 138.5-93.5T480-560q92 0 171.5 35T790-430l-84 84q-44-44-102-69t-124-25q-66 0-124 25t-102 69ZM84-516 0-600q92-94 215-147t265-53q142 0 265 53t215 147l-84 84q-77-77-178.5-120.5T480-680q-116 0-217.5 43.5T84-516Z",
    BLUETOOTH => "M440-80v-304L256-200l-56-56 224-224-224-224 56-56 184 184v-304h40l228 228-172 172 172 172L480-80h-40Zm80-496 76-76-76-74v150Zm0 342 76-74-76-76v150Z",
    NOTIFICATIONS => "M160-200v-80h80v-280q0-83 50-147.5T420-792v-28q0-25 17.5-42.5T480-880q25 0 42.5 17.5T540-820v28q80 20 130 84.5T720-560v280h80v80H160Zm320-300Zm0 420q-33 0-56.5-23.5T400-160h160q0 33-23.5 56.5T480-80ZM320-280h320v-280q0-66-47-113t-113-47q-66 0-113 47t-47 113v280Z",
    NOTIFICATIONS_FILLED => "M160-200v-80h80v-280q0-83 50-147.5T420-792v-28q0-25 17.5-42.5T480-880q25 0 42.5 17.5T540-820v28q80 20 130 84.5T720-560v280h80v80H160ZM480-80q-33 0-56.5-23.5T400-160h160q0 33-23.5 56.5T480-80Z",
    DARK_MODE => "M480-120q-150 0-255-105T120-480q0-150 105-255t255-105q14 0 27.5 1t26.5 3q-41 29-65.5 75.5T444-660q0 90 63 153t153 63q55 0 101-24.5t75-65.5q2 13 3 26.5t1 27.5q0 150-105 255T480-120Zm0-80q88 0 158-48.5T740-375q-20 5-40 8t-40 3q-123 0-209.5-86.5T364-660q0-20 3-40t8-40q-78 32-126.5 102T200-480q0 116 82 198t198 82Zm-10-270Z",
    DARK_MODE_FILLED => "M480-120q-150 0-255-105T120-480q0-150 105-255t255-105q14 0 27.5 1t26.5 3q-41 29-65.5 75.5T444-660q0 90 63 153t153 63q55 0 101-24.5t75-65.5q2 13 3 26.5t1 27.5q0 150-105 255T480-120Z",
    SCHEDULE => "m612-292 56-56-148-148v-184h-80v216l172 172ZM480-80q-83 0-156-31.5T197-197q-54-54-85.5-127T80-480q0-83 31.5-156T197-763q54-54 127-85.5T480-880q83 0 156 31.5T763-763q54 54 85.5 127T880-480q0 83-31.5 156T763-197q-54 54-127 85.5T480-80Zm0-400Zm0 320q133 0 226.5-93.5T800-480q0-133-93.5-226.5T480-800q-133 0-226.5 93.5T160-480q0 133 93.5 226.5T480-160Z",
    SCHEDULE_FILLED => "m612-292 56-56-148-148v-184h-80v216l172 172ZM480-80q-83 0-156-31.5T197-197q-54-54-85.5-127T80-480q0-83 31.5-156T197-763q54-54 127-85.5T480-880q83 0 156 31.5T763-763q54 54 85.5 127T880-480q0 83-31.5 156T763-197q-54 54-127 85.5T480-80Z",
    TEXT_FIELDS => "M280-160v-520H80v-120h520v120H400v520H280Zm360 0v-320H520v-120h360v120H760v320H640Z",
    INBOX => "M200-120q-33 0-56.5-23.5T120-200v-560q0-33 23.5-56.5T200-840h560q33 0 56.5 23.5T840-760v560q0 33-23.5 56.5T760-120H200Zm0-80h560v-120H640q-30 38-71.5 59T480-240q-47 0-88.5-21T320-320H200v120Zm280-120q38 0 69-22t43-58h168v-360H200v360h168q12 36 43 58t69 22ZM200-200h560-560Z",
    INBOX_FILLED => "M200-120q-33 0-56.5-23.5T120-200v-560q0-33 23.5-56.5T200-840h560q33 0 56.5 23.5T840-760v560q0 33-23.5 56.5T760-120H200Zm280-200q38 0 69-22t43-58h168v-360H200v360h168q12 36 43 58t69 22Z",
    STAR => "m354-287 126-76 126 77-33-144 111-96-146-13-58-136-58 135-146 13 111 97-33 143ZM233-120l65-281L80-590l288-25 112-265 112 265 288 25-218 189 65 281-247-149-247 149Zm247-350Z",
    STAR_FILLED => "m233-120 65-281L80-590l288-25 112-265 112 265 288 25-218 189 65 281-247-149-247 149Z",
    PERSON => "M480-480q-66 0-113-47t-47-113q0-66 47-113t113-47q66 0 113 47t47 113q0 66-47 113t-113 47ZM160-160v-112q0-34 17.5-62.5T224-378q62-31 126-46.5T480-440q66 0 130 15.5T736-378q29 15 46.5 43.5T800-272v112H160Zm80-80h480v-32q0-11-5.5-20T700-306q-54-27-109-40.5T480-360q-56 0-111 13.5T260-306q-9 5-14.5 14t-5.5 20v32Zm240-320q33 0 56.5-23.5T560-640q0-33-23.5-56.5T480-720q-33 0-56.5 23.5T400-640q0 33 23.5 56.5T480-560Zm0-80Zm0 400Z",
    PERSON_FILLED => "M480-480q-66 0-113-47t-47-113q0-66 47-113t113-47q66 0 113 47t47 113q0 66-47 113t-113 47ZM160-160v-112q0-34 17.5-62.5T224-378q62-31 126-46.5T480-440q66 0 130 15.5T736-378q29 15 46.5 43.5T800-272v112H160Z",
    ARCHIVE => "m480-240 160-160-56-56-64 64v-168h-80v168l-64-64-56 56 160 160ZM200-640v440h560v-440H200Zm0 520q-33 0-56.5-23.5T120-200v-499q0-14 4.5-27t13.5-24l50-61q11-14 27.5-21.5T250-840h460q18 0 34.5 7.5T772-811l50 61q9 11 13.5 24t4.5 27v499q0 33-23.5 56.5T760-120H200Zm16-600h528l-34-40H250l-34 40Zm264 300Z",
    ARCHIVE_FILLED => "m480-240 160-160-56-56-64 64v-168h-80v168l-64-64-56 56 160 160ZM200-120q-33 0-56.5-23.5T120-200v-499q0-14 4.5-27t13.5-24l50-61q11-14 27.5-21.5T250-840h460q18 0 34.5 7.5T772-811l50 61q9 11 13.5 24t4.5 27v499q0 33-23.5 56.5T760-120H200Zm16-600h528l-34-40H250l-34 40Z",
    DELETE => "M280-120q-33 0-56.5-23.5T200-200v-520h-40v-80h200v-40h240v40h200v80h-40v520q0 33-23.5 56.5T680-120H280Zm400-600H280v520h400v-520ZM360-280h80v-360h-80v360Zm160 0h80v-360h-80v360ZM280-720v520-520Z",
    DELETE_FILLED => "M280-120q-33 0-56.5-23.5T200-200v-520h-40v-80h200v-40h240v40h200v80h-40v520q0 33-23.5 56.5T680-120H280Zm80-160h80v-360h-80v360Zm160 0h80v-360h-80v360Z",
    SHARE => "M720-80q-50 0-85-35t-35-85q0-7 1-14.5t3-13.5L322-392q-17 15-38 23.5t-44 8.5q-50 0-85-35t-35-85q0-50 35-85t85-35q23 0 44 8.5t38 23.5l282-164q-2-6-3-13.5t-1-14.5q0-50 35-85t85-35q50 0 85 35t35 85q0 50-35 85t-85 35q-23 0-44-8.5T638-672L356-508q2 6 3 13.5t1 14.5q0 7-1 14.5t-3 13.5l282 164q17-15 38-23.5t44-8.5q50 0 85 35t35 85q0 50-35 85t-85 35Zm0-640q17 0 28.5-11.5T760-760q0-17-11.5-28.5T720-800q-17 0-28.5 11.5T680-760q0 17 11.5 28.5T720-720ZM240-440q17 0 28.5-11.5T280-480q0-17-11.5-28.5T240-520q-17 0-28.5 11.5T200-480q0 17 11.5 28.5T240-440Zm480 280q17 0 28.5-11.5T760-200q0-17-11.5-28.5T720-240q-17 0-28.5 11.5T680-200q0 17 11.5 28.5T720-160Zm0-600ZM240-480Zm480 280Z",
    SHARE_FILLED => "M720-80q-50 0-85-35t-35-85q0-7 1-14.5t3-13.5L322-392q-17 15-38 23.5t-44 8.5q-50 0-85-35t-35-85q0-50 35-85t85-35q23 0 44 8.5t38 23.5l282-164q-2-6-3-13.5t-1-14.5q0-50 35-85t85-35q50 0 85 35t35 85q0 50-35 85t-85 35q-23 0-44-8.5T638-672L356-508q2 6 3 13.5t1 14.5q0 7-1 14.5t-3 13.5l282 164q17-15 38-23.5t44-8.5q50 0 85 35t35 85q0 50-35 85t-85 35Z",
    LIGHT_MODE => "M480-360q50 0 85-35t35-85q0-50-35-85t-85-35q-50 0-85 35t-35 85q0 50 35 85t85 35Zm0 80q-83 0-141.5-58.5T280-480q0-83 58.5-141.5T480-680q83 0 141.5 58.5T680-480q0 83-58.5 141.5T480-280ZM200-440H40v-80h160v80Zm720 0H760v-80h160v80ZM440-760v-160h80v160h-80Zm0 720v-160h80v160h-80ZM256-650l-101-97 57-59 96 100-52 56Zm492 496-97-101 53-55 101 97-57 59Zm-98-550 97-101 59 57-100 96-56-52ZM154-212l101-97 55 53-97 101-59-57Zm326-268Z",
    LIGHT_MODE_FILLED => "M480-280q-83 0-141.5-58.5T280-480q0-83 58.5-141.5T480-680q83 0 141.5 58.5T680-480q0 83-58.5 141.5T480-280ZM200-440H40v-80h160v80Zm720 0H760v-80h160v80ZM440-760v-160h80v160h-80Zm0 720v-160h80v160h-80ZM256-650l-101-97 57-59 96 100-52 56Zm492 496-97-101 53-55 101 97-57 59Zm-98-550 97-101 59 57-100 96-56-52ZM154-212l101-97 55 53-97 101-59-57Z",
    SETTINGS => "m370-80-16-128q-13-5-24.5-12T307-235l-119 50L78-375l103-78q-1-7-1-13.5v-27q0-6.5 1-13.5L78-585l110-190 119 50q11-8 23-15t24-12l16-128h220l16 128q13 5 24.5 12t22.5 15l119-50 110 190-103 78q1 7 1 13.5v27q0 6.5-2 13.5l103 78-110 190-118-50q-11 8-23 15t-24 12L590-80H370Zm70-80h79l14-106q31-8 57.5-23.5T639-327l99 41 39-68-86-65q5-14 7-29.5t2-31.5q0-16-2-31.5t-7-29.5l86-65-39-68-99 42q-22-23-48.5-38.5T533-694l-13-106h-79l-14 106q-31 8-57.5 23.5T321-633l-99-41-39 68 86 64q-5 15-7 30t-2 32q0 16 2 31t7 30l-86 65 39 68 99-42q22 23 48.5 38.5T427-266l13 106Zm42-180q58 0 99-41t41-99q0-58-41-99t-99-41q-59 0-99.5 41T342-480q0 58 40.5 99t99.5 41Zm-2-140Z",
    SETTINGS_FILLED => "m370-80-16-128q-13-5-24.5-12T307-235l-119 50L78-375l103-78q-1-7-1-13.5v-27q0-6.5 1-13.5L78-585l110-190 119 50q11-8 23-15t24-12l16-128h220l16 128q13 5 24.5 12t22.5 15l119-50 110 190-103 78q1 7 1 13.5v27q0 6.5-2 13.5l103 78-110 190-118-50q-11 8-23 15t-24 12L590-80H370Zm112-260q58 0 99-41t41-99q0-58-41-99t-99-41q-59 0-99.5 41T342-480q0 58 40.5 99t99.5 41Z",
    CLOSE => "m256-200-56-56 224-224-224-224 56-56 224 224 224-224 56 56-224 224 224 224-56 56-224-224-224 224Z",
    CHECK => "M382-240 154-468l57-57 171 171 367-367 57 57-424 424Z",
    MORE_VERT => "M480-160q-33 0-56.5-23.5T400-240q0-33 23.5-56.5T480-320q33 0 56.5 23.5T560-240q0 33-23.5 56.5T480-160Zm0-240q-33 0-56.5-23.5T400-480q0-33 23.5-56.5T480-560q33 0 56.5 23.5T560-480q0 33-23.5 56.5T480-400Zm0-240q-33 0-56.5-23.5T400-720q0-33 23.5-56.5T480-800q33 0 56.5 23.5T560-720q0 33-23.5 56.5T480-640Z",
    ARROW_DROP_DOWN => "M480-360 280-560h400L480-360Z",
    CHEVRON_LEFT => "M560-240 320-480l240-240 56 56-184 184 184 184-56 56Z",
    CHEVRON_RIGHT => "M504-480 320-664l56-56 240 240-240 240-56-56 184-184Z",
    SNOOZE => "M380-334h200v-60H468l112-126v-54H380v60h114L380-386v52ZM480-80q-75 0-140.5-28.5t-114-77q-48.5-48.5-77-114T120-440q0-75 28.5-140.5t77-114q48.5-48.5 114-77T480-800q75 0 140.5 28.5t114 77q48.5 48.5 77 114T840-440q0 75-28.5 140.5t-77 114q-48.5 48.5-114 77T480-80Zm0-360ZM224-866l56 56-170 170-56-56 170-170Zm512 0 170 170-56 56-170-170 56-56ZM480-160q117 0 198.5-81.5T760-440q0-117-81.5-198.5T480-720q-117 0-198.5 81.5T200-440q0 117 81.5 198.5T480-160Z",
    EVENT => "M580-240q-42 0-71-29t-29-71q0-42 29-71t71-29q42 0 71 29t29 71q0 42-29 71t-71 29ZM200-80q-33 0-56.5-23.5T120-160v-560q0-33 23.5-56.5T200-800h40v-80h80v80h320v-80h80v80h40q33 0 56.5 23.5T840-720v560q0 33-23.5 56.5T760-80H200Zm0-80h560v-400H200v400Zm0-480h560v-80H200v80Zm0 0v-80 80Z",
    PHOTO_LIBRARY => "M360-400h400L622-580l-92 120-62-80-108 140Zm-40 160q-33 0-56.5-23.5T240-320v-480q0-33 23.5-56.5T320-880h480q33 0 56.5 23.5T880-800v480q0 33-23.5 56.5T800-240H320Zm0-80h480v-480H320v480ZM160-80q-33 0-56.5-23.5T80-160v-560h80v560h560v80H160Zm160-720v480-480Z",
    LINK => "M440-280H280q-83 0-141.5-58.5T80-480q0-83 58.5-141.5T280-680h160v80H280q-50 0-85 35t-35 85q0 50 35 85t85 35h160v80ZM320-440v-80h320v80H320Zm200 160v-80h160q50 0 85-35t35-85q0-50-35-85t-85-35H520v-80h160q83 0 141.5 58.5T880-480q0 83-58.5 141.5T680-280H520Z",
    BLOCK => "M480-80q-83 0-156-31.5T197-197q-54-54-85.5-127T80-480q0-83 31.5-156T197-763q54-54 127-85.5T480-880q83 0 156 31.5T763-763q54 54 85.5 127T880-480q0 83-31.5 156T763-197q-54 54-127 85.5T480-80Zm0-80q54 0 104-17.5t92-50.5L228-676q-33 42-50.5 92T160-480q0 134 93 227t227 93Zm252-124q33-42 50.5-92T800-480q0-134-93-227t-227-93q-54 0-104 17.5T284-732l448 448Z",
    NOTIFICATIONS_OFF => "M160-200v-80h80v-280q0-33 8.5-65t25.5-61l60 60q-7 16-10.5 32.5T320-560v280h248L56-792l56-56 736 736-56 56-146-144H160Zm560-154-80-80v-126q0-66-47-113t-113-47q-26 0-50 8t-44 24l-58-58q20-16 43-28t49-18v-28q0-25 17.5-42.5T480-880q25 0 42.5 17.5T540-820v28q80 20 130 84.5T720-560v206Zm-276-50Zm36 324q-33 0-56.5-23.5T400-160h160q0 33-23.5 56.5T480-80Zm33-481Z",
    SEND => "M120-160v-640l760 320-760 320Zm80-120 474-200-474-200v140l240 60-240 60v140Zm0 0v-400 400Z",
    }
}
