//! Characters that don't print as themselves: what a command or a call shows must be what runs,
//! so these are shown as escapes ([`escaped`]) wherever one is rendered.

/// A character that prints as nothing or changes how the text around it reads: Unicode format
/// characters (bidi overrides, zero-width), and the line and paragraph separators U+2028 and
/// U+2029, which break a line where `str::lines` doesn't.
pub fn invisible(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E | 0x200B..=0x200F
        | 0x2028..=0x2029 | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD
        | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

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
    let body = text.strip_suffix('\r');
    let shown: String = body
        .unwrap_or(text)
        .chars()
        .map(|c| if (c.is_control() && c != '\t') || invisible(c) { c.escape_unicode().to_string() } else { c.to_string() })
        .collect();
    if body.is_some() { shown + "\r" } else { shown }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_doesnt_print_is_escaped() {
        assert_eq!(escaped("rm -rf ~ #\u{202e}efas ohce\u{200b}"), "rm -rf ~ #\\u{202e}efas ohce\\u{200b}");
        assert_eq!(escaped("a\u{2028}b\tc\nd"), "a\\u{2028}b\\u{9}c\nd");
        assert!(!invisible('a') && invisible('\u{2029}'));
        assert_eq!(escaped_line("\tif x\u{202e} {\u{7}\r"), "\tif x\\u{202e} {\\u{7}\r");
    }
}
