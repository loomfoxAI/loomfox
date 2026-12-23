//! Characters that don't print as themselves, by one rule the Mac and both phones share: what
//! a command shows must be what runs, so these are drawn as their codes wherever one is shown.

/// A character that prints as nothing, as a blank that isn't a plain space, or changes how the
/// text around it reads: every Default_Ignorable_Code_Point (bidi controls, zero-width
/// characters, variation selectors, Hangul fillers, tags), the other format characters, the
/// line and paragraph separators U+2028 and U+2029 (which break a line where `str::lines`
/// doesn't), the space separators other than U+0020, and the blank Braille pattern U+2800.
pub fn invisible(c: char) -> bool {
    matches!(c as u32,
        0xA0 | 0xAD | 0x34F | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x115F..=0x1160
        | 0x1680 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x2000..=0x200F | 0x2028..=0x202F | 0x205F..=0x206F
        | 0x2800 | 0x3000 | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x110BD | 0x110CD
        | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// Whether `text` holds anything that doesn't print as itself: a control character other than
/// the line break, or an [`invisible`] one.
pub fn hides_anything(text: &str) -> bool {
    text.chars().any(|c| (c.is_control() && c != '\n') || invisible(c))
}

/// `text` with every control character but the line break, and every [`invisible`] one, drawn
/// as its code (`⟨U+202E⟩`; a tab as `⟨tab⟩`), for a phone to show.
pub fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push_str("⟨tab⟩"),
            c if c.is_control() || invisible(c) => out.push_str(&format!("⟨U+{:04X}⟩", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_the_rule_flags_is_drawn_as_its_code() {
        for c in (0..=0x10FFFFu32).filter_map(char::from_u32).filter(|c| *c != '\n' && (c.is_control() || invisible(*c))) {
            let text = format!("a{c}b");
            assert!(hides_anything(&text), "{:04X}", c as u32);
            let drawn = shown(&text);
            assert!(!drawn.contains(c), "{:04X} stays in {drawn:?}", c as u32);
            assert!(!hides_anything(&drawn), "{:04X}", c as u32);
        }
        assert_eq!(shown("echo \u{202E}fdp.exe\nls"), "echo ⟨U+202E⟩fdp.exe\nls");
        assert!(!hides_anything("git push origin main\nls"));
    }
}
