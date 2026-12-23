//! Characters that don't print as themselves: what a command or a call shows must be what runs,
//! so these are shown as escapes ([`escaped`]) wherever one is rendered.

/// A character that prints as nothing or changes how the text around it reads: the one rule
/// the Mac and both phones share, kept in `loomfox-link`.
pub use loomfox_link::visible::invisible;

/// `text` with every character that doesn't print as itself (controls but the line break,
/// [`invisible`] ones) shown as an escape (`\u{202e}`).
pub fn escaped(text: &str) -> String {
    text.chars()
        .map(|c| if (c.is_control() && c != '\n') || invisible(c) { c.escape_unicode().to_string() } else { c.to_string() })
        .collect()
}

/// [`escaped`], for a line of a file's text: tabs stay as they are, and so does the `\r` that
/// ends a CRLF line; every other control and every [`invisible`] character shows as an escape.
pub fn escaped_line(text: &str) -> String {
    escaped_line_and_whether(text).0
}

/// [`escaped_line`], and whether it escaped anything (then the line shown isn't the line held,
/// byte for byte: text that itself reads `\u{202e}` looks the same as an escape).
pub fn escaped_line_and_whether(text: &str) -> (String, bool) {
    let body = text.strip_suffix('\r');
    let mut changed = false;
    let mut shown: String = body
        .unwrap_or(text)
        .chars()
        .map(|c| {
            if (c.is_control() && c != '\t') || invisible(c) {
                changed = true;
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect();
    if body.is_some() {
        shown.push('\r');
    }
    (shown, changed)
}

/// Display columns (a tab counts as eight) at which a run of blanks can push the rest of a
/// line out of view, even where lines wrap.
pub const LONG_BLANK_RUN: usize = 80;

/// Whether `text` holds a run of spaces and tabs at least [`LONG_BLANK_RUN`] columns wide.
pub fn padded(text: &[u8]) -> bool {
    let mut run = 0usize;
    for byte in text {
        run = match byte {
            b' ' => run + 1,
            b'\t' => run + 8,
            _ => 0,
        };
        if run >= LONG_BLANK_RUN {
            return true;
        }
    }
    false
}

/// Whether `text` has a character [`escaped`] would show as an escape (a line break too).
pub fn needs_escape(text: &str) -> bool {
    text.chars().any(|c| c.is_control() || invisible(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_doesnt_print_is_escaped() {
        assert_eq!(escaped("rm -rf ~ #\u{202e}efas ohce\u{200b}"), "rm -rf ~ #\\u{202e}efas ohce\\u{200b}");
        assert_eq!(escaped("a\u{2028}b\tc\nd"), "a\\u{2028}b\\u{9}c\nd");
        assert!(!invisible('a') && invisible('\u{2029}'));
        assert!(padded(format!("a{}b", "\t".repeat(10)).as_bytes()) && !padded(format!("a{}b", " ".repeat(79)).as_bytes()));
        assert!(needs_escape("a\u{200b}.md") && needs_escape("a\nb") && !needs_escape("docs/a.md"));
        assert_eq!(escaped_line("\tif x\u{202e} {\u{7}\r"), "\tif x\\u{202e} {\\u{7}\r");
    }
}
