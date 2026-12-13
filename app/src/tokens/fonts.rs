//! Bundled fonts. Inter for the UI and Georgia for headlines. No monospace in the UI, ever (the
//! user's rule): IDs, paths, commands and code are Inter too. The one exception is the terminal
//! grid, which needs every cell the same width: it uses `code()`, IBM Plex Mono if installed,
//! else the bundled JetBrains Mono. See assets/fonts/README.md for licenses.

use std::borrow::Cow;

use gpui::{App, FontFeatures, SharedString};

pub const SANS: &str = "Inter";
/// The headlines' serif: Georgia, which ships with macOS; never bundled.
const SERIF: &str = "Georgia";
/// What headlines use, found once at start: Georgia if the system has it, else Inter.
static HEADLINE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
/// The brandbook's code font, used when it is installed.
const PREFERRED_MONO: &str = "IBM Plex Mono";
const BUNDLED_MONO: &str = "JetBrains Mono";
/// What code text uses, found once at start: listing the system's fonts takes milliseconds, and
/// pages ask for the code font many times a frame.
static MONO: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The bundled fonts' files: also what a monogram portrait is drawn with, so it looks the same
/// on every machine.
pub const BUNDLED: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/Inter-400.ttf"),
    include_bytes!("../../assets/fonts/Inter-500.ttf"),
    include_bytes!("../../assets/fonts/Inter-600.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-400.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-500.ttf"),
];

pub fn load(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = BUNDLED.iter().map(|bytes| Cow::Borrowed(*bytes)).collect();
    // Without them GPUI falls back to the system font, so a failure is worth a line, not a crash.
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("loomfox: failed to load bundled fonts: {error:#}");
    }
    let installed = cx.text_system().all_font_names();
    let _ = HEADLINE.set(if installed.iter().any(|name| name == SERIF) { SERIF } else { SANS });
    let _ = MONO.set(if installed.iter().any(|name| name == PREFERRED_MONO) { PREFERRED_MONO } else { BUNDLED_MONO });
}

/// The headline family: Georgia, else Inter (its italic set by `.italic()` either way).
pub fn headline() -> &'static str {
    HEADLINE.get().copied().unwrap_or(SANS)
}

/// Inter's tabular figures (OpenType `tnum`): every digit as wide as the others, so numbers
/// that change or stack (percentages, money, durations, counts, clock times) don't jitter.
/// UI numbers use this; the code font is only for the terminal grid.
pub fn numeric() -> FontFeatures {
    // One shared list: text styles are built many times a frame.
    static TNUM: std::sync::LazyLock<FontFeatures> =
        std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    TNUM.clone()
}

/// What IDs, paths, commands, timestamps and file contents use in the UI: Inter. Pair it with
/// `numeric()` where digits should line up.
pub fn mono(_cx: &App) -> SharedString {
    SharedString::new_static(SANS)
}

/// The terminal grid's font, the only monospace in the app: IBM Plex Mono if the system has it,
/// else the bundled JetBrains Mono.
pub fn code(cx: &App) -> SharedString {
    let found = MONO.get_or_init(|| {
        let installed = cx.text_system().all_font_names();
        if installed.iter().any(|name| name == PREFERRED_MONO) { PREFERRED_MONO } else { BUNDLED_MONO }
    });
    SharedString::new_static(found)
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_use_tabular_figures() {
        assert_eq!(super::numeric().tag_value_list(), [("tnum".to_string(), 1)]);
    }
}
