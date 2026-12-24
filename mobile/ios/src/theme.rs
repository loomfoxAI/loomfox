//! Design tokens shared by every hyuskui component.
//!
//! Install once with `cargo hyuskui init`, then edit freely: the file is yours.

// Not every app uses every token.
#![allow(dead_code)]

use gpui::{hsla, px, App, Bounds, FocusHandle, Global, Hsla, InteractiveElement, Pixels, WeakFocusHandle, Window};

#[derive(Clone, Debug)]
pub struct Theme {
    pub background: Hsla,
    pub foreground: Hsla,
    pub card: Hsla,
    pub card_foreground: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    pub secondary: Hsla,
    pub secondary_foreground: Hsla,
    pub accent: Hsla,
    pub accent_foreground: Hsla,
    pub destructive: Hsla,
    pub destructive_foreground: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub ring: Hsla,
    pub radius: Pixels,
}

impl Global for Theme {}

/// HSL helper that takes degrees and percentages, like CSS.
fn c(h: f32, s: f32, l: f32) -> Hsla {
    hsla(h / 360.0, s / 100.0, l / 100.0, 1.0)
}

/// A `#rrggbb` color.
fn hex(rgb: u32) -> Hsla {
    gpui::rgb(rgb).into()
}

impl Theme {
    /// shadcn/ui's neutral theme as its docs (base-nova) serve it.
    pub fn light() -> Self {
        Self {
            background: hex(0xffffff),
            foreground: hex(0x000000),
            card: hex(0xffffff),
            card_foreground: hex(0x000000),
            muted: hex(0xf5f5f5),
            muted_foreground: hex(0x737373),
            primary: hex(0x000000),
            primary_foreground: hex(0xfafafa),
            secondary: hex(0xf5f5f5),
            secondary_foreground: hex(0x171717),
            accent: hex(0xf5f5f5),
            accent_foreground: hex(0x171717),
            destructive: hex(0xe7000b),
            destructive_foreground: hex(0xfafafa),
            border: hex(0xe5e5e5),
            input: hex(0xe5e5e5),
            ring: hex(0xa1a1a1),
            radius: px(10.0),
        }
    }

    /// Loomfox's dark palette, from the brandbook: night background, near-black panels, chalk
    /// text and fox orange as the accent.
    pub fn dark() -> Self {
        Self {
            background: hex(0x0b0b0c),
            foreground: hex(0xf6f5f4),
            card: hex(0x101011),
            card_foreground: hex(0xf6f5f4),
            muted: hex(0x141416),
            muted_foreground: hex(0xaaa9ad),
            primary: hex(0xff9a4b),
            primary_foreground: hex(0x0b0b0c),
            secondary: hex(0x1c1c1f),
            secondary_foreground: hex(0xf6f5f4),
            accent: hex(0x1f1f22),
            accent_foreground: hex(0xf6f5f4),
            destructive: hex(0xff6467),
            destructive_foreground: hex(0xf6f5f4),
            border: hex(0x303032),
            input: hex(0x303032),
            ring: hex(0xff9a4b),
            radius: px(8.0),
        }
    }

    /// shadcn's corner scale, all derived from `radius` (its `--radius`, 10px by default), so
    /// changing the one value rounds every component in proportion.
    /// `rounded-sm`: 6px by default.
    pub fn radius_sm(&self) -> Pixels {
        self.radius * 0.6
    }

    /// `rounded-md`: 8px by default.
    pub fn radius_md(&self) -> Pixels {
        self.radius * 0.8
    }

    /// `rounded-lg`, the radius itself: 10px by default.
    pub fn radius_lg(&self) -> Pixels {
        self.radius
    }

    /// `rounded-xl`: 14px by default.
    pub fn radius_xl(&self) -> Pixels {
        self.radius * 1.4
    }

    /// `rounded-2xl`: 18px by default.
    pub fn radius_2xl(&self) -> Pixels {
        self.radius * 1.8
    }

    /// `rounded-3xl`: 22px by default.
    pub fn radius_3xl(&self) -> Pixels {
        self.radius * 2.2
    }

    /// `rounded-4xl`: 26px by default.
    pub fn radius_4xl(&self) -> Pixels {
        self.radius * 2.6
    }
}

/// `cx.theme()` from anywhere you hold an `&App`.
pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

/// How many full-window layers (modals, sheets, drawers, menus) drew this frame. Apps can
/// ignore it. A host that shows a GPUI view in a smaller frame, like the docs site's previews,
/// reads it to grow the frame to the whole page while an overlay is up.
#[derive(Default)]
pub struct OverlayCount(pub usize);

impl Global for OverlayCount {}

/// Set by a host that grows the view's frame to the whole page while an overlay is up, like the
/// docs site's previews. Overlays that anchor to a trigger, such as a hover card, wait for the
/// frame to grow before placing themselves. Apps leave it unset.
#[derive(Default)]
pub struct OverlayHost;

impl Global for OverlayHost {}

/// Called by overlay components each frame they are showing.
pub fn mark_overlay(cx: &mut App) {
    cx.default_global::<OverlayCount>().0 += 1;
    // Loomfox: noted for the Simulator screen tests (debug builds only, see probe.rs).
    crate::probe::overlay();
}

/// Where the toasts drew this frame, in window coordinates. Apps can ignore it. A host like the
/// docs site's previews reads it to float toasts in the page's corner while the rest of the page
/// keeps working, since toasts, unlike a modal, don't block what's behind them.
#[derive(Default)]
pub struct ToastArea(pub Option<Bounds<Pixels>>);

impl Global for ToastArea {}

/// The control code focused with [`focus_visibly`]. Its focus ring shows even though the pointer
/// was used last, until the next pointer press.
#[derive(Default)]
struct VisibleFocus(Option<WeakFocusHandle>);

impl Global for VisibleFocus {}

/// Focuses `handle` and shows its focus ring, as a browser does when a script moves focus after
/// keyboard use. A form's `set_focus` uses it, so focus moved to an error is easy to find.
pub fn focus_visibly(handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus(handle, cx);
    cx.set_global(VisibleFocus(Some(handle.downgrade())));
}

/// Whether a control draws its focus ring, like CSS `:focus-visible`: it has focus, and the
/// keyboard was used last or code moved focus there with [`focus_visibly`].
pub fn focus_visible(handle: &FocusHandle, window: &Window, cx: &App) -> bool {
    handle.is_focused(window) && (window.last_input_was_keyboard() || focused_visibly(handle, cx))
}

fn focused_visibly(handle: &FocusHandle, cx: &App) -> bool {
    cx.try_global::<VisibleFocus>()
        .and_then(|focus| focus.0.as_ref()?.upgrade())
        .is_some_and(|focused| &focused == handle)
}

/// Ends a ring from [`focus_visibly`] on the next pointer press, inside the control or out, as
/// `:focus-visible` ends. Focusable controls add it to the element that tracks their focus.
pub trait FocusRing: InteractiveElement {
    fn end_visible_focus_on_press(self, handle: &FocusHandle, cx: &App) -> Self {
        if !focused_visibly(handle, cx) {
            return self;
        }
        let end = |window: &mut Window, cx: &mut App| {
            cx.set_global(VisibleFocus(None));
            window.refresh();
        };
        self.capture_any_mouse_down(move |_, window, cx| end(window, cx))
            .on_mouse_down_out(move |_, window, cx| end(window, cx))
    }
}

impl<E: InteractiveElement> FocusRing for E {}

/// Call once at startup, before opening a window.
pub fn init(cx: &mut App) {
    // Dark only for now: the phone's light theme is designed later.
    cx.set_global(Theme::dark());
}
