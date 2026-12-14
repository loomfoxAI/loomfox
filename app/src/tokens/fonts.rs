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
    use std::path::Path;

    /// The few files that may draw text in the code font.
    const CODE_FONT_FILES: [&str; 7] = [
        "main.rs",
        "shell.rs",
        "shell/organisms/terminal_view.rs",
        "shell/organisms/diff_view.rs",
        "shell/organisms/viewer.rs",
        "shell/organisms/markdown.rs",
        "shell/pages/approval_detail.rs",
    ];

    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn only_code_views_draw_in_the_code_font() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut offenders = Vec::new();
        for file in files {
            let rel = file.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            if rel == "tokens/fonts.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            for (ix, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                let compact: String = code.split_whitespace().collect();
                // The monospace font itself: only the terminal grid draws in it.
                if compact.contains("fonts::code(") && rel != "shell/organisms/terminal_view.rs" {
                    offenders.push(format!("{rel}:{} (fonts::code is the terminal grid's alone)", ix + 1));
                }
                if CODE_FONT_FILES.contains(&rel.as_str()) {
                    continue;
                }
                if compact.contains("fonts::mono(") || compact.contains("font_family(mono") || compact.contains("font_family(self.mono") {
                    offenders.push(format!("{rel}:{}", ix + 1));
                }
            }
        }
        assert!(offenders.is_empty(), "text outside a terminal, viewer or diff is drawn in the UI font (fonts::SANS with fonts::numeric()), not the code font: {offenders:?}");
    }

    #[test]
    fn numbers_use_tabular_figures() {
        assert_eq!(super::numeric().tag_value_list(), [("tnum".to_string(), 1)]);
    }
}
