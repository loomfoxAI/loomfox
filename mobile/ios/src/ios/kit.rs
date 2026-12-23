//! Shared pieces of the hyuskui iOS components: the iOS type scale and system colors, and grouped-list
//! surfaces from the theme. The touch handling they build on (springs, drags, long presses, safe
//! areas) lives in `crate::touch`, re-exported here.

use gpui::{hsla, Hsla};

use crate::theme::Theme;

pub use crate::touch::*;

/// iOS text sizes, in points (Apple's default "Large" Dynamic Type size).
pub mod text {
    pub const LARGE_TITLE: f32 = 34.0;
    pub const TITLE3: f32 = 20.0;
    pub const BODY: f32 = 17.0;
    pub const CALLOUT: f32 = 16.0;
    pub const SUBHEADLINE: f32 = 15.0;
    pub const FOOTNOTE: f32 = 13.0;
    pub const CAPTION: f32 = 12.0;
    pub const CAPTION2: f32 = 11.0;
    /// Tab bar labels.
    pub const TAB: f32 = 10.0;
}


/// iOS system colors (light appearance), for icon tiles and accents.
pub mod system {
    use gpui::{rgb, Hsla};

    pub fn blue() -> Hsla {
        rgb(0x007aff).into()
    }
    /// Loomfox's tint for text buttons (Back, Done, Cancel): the boards' apricot.
    pub fn tint() -> Hsla {
        rgb(0xffc28c).into()
    }
    pub fn green() -> Hsla {
        rgb(0x34c759).into()
    }
    pub fn indigo() -> Hsla {
        rgb(0x5856d6).into()
    }
    pub fn orange() -> Hsla {
        rgb(0xff9500).into()
    }
    pub fn pink() -> Hsla {
        rgb(0xff2d55).into()
    }
    pub fn purple() -> Hsla {
        rgb(0xaf52de).into()
    }
    /// Loomfox's red, from the boards.
    pub fn red() -> Hsla {
        rgb(0xf26d6d).into()
    }
    pub fn teal() -> Hsla {
        rgb(0x30b0c7).into()
    }
    pub fn yellow() -> Hsla {
        rgb(0xffcc00).into()
    }
    pub fn gray() -> Hsla {
        rgb(0x8e8e93).into()
    }
}

pub fn is_dark(theme: &Theme) -> bool {
    theme.background.l < 0.5
}

/// The page behind grouped lists, like `systemGroupedBackground`.
pub fn grouped_background(theme: &Theme) -> Hsla {
    if is_dark(theme) {
        theme.background
    } else {
        theme.muted
    }
}

/// A grouped list's cells and other raised surfaces, like `secondarySystemGroupedBackground`.
pub fn grouped_surface(theme: &Theme) -> Hsla {
    if is_dark(theme) {
        theme.card.blend(theme.foreground.opacity(0.04))
    } else {
        theme.background
    }
}

/// A row being pressed.
pub fn pressed(theme: &Theme) -> Hsla {
    theme.foreground.opacity(if is_dark(theme) { 0.12 } else { 0.08 })
}

/// Bars over content (tab bar, navigation bar): the background, slightly translucent.
pub fn bar_background(theme: &Theme) -> Hsla {
    theme.background.opacity(0.94)
}

/// The dimming behind sheets and action sheets.
pub fn scrim(progress: f32) -> Hsla {
    hsla(0.0, 0.0, 0.0, 0.4 * progress.clamp(0.0, 1.0))
}
