//! Key presses to the bytes a terminal program expects (xterm conventions).

/// A key press, independent of the UI toolkit. `key` uses GPUI's names: `a`, `enter`,
/// `backspace`, `tab`, `escape`, `up`, `pageup`, `f1`, `space`, ...; `key_char` is the text the
/// key would type, if any.
#[derive(Clone, Debug, Default)]
pub struct KeyInput<'a> {
    pub key: &'a str,
    pub key_char: Option<&'a str>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command (macOS) / Super. Those keys belong to the app, so they map to nothing.
    pub platform: bool,
}

/// The bytes for `input`, or `None` if the terminal should not get it. `app_cursor` is DECCKM
/// (set by full-screen programs), which changes what arrows and Home/End send.
pub fn key_to_bytes(input: &KeyInput, app_cursor: bool) -> Option<Vec<u8>> {
    if input.platform {
        return None;
    }
    // xterm's modifier parameter: 1 + shift + 2*alt + 4*ctrl.
    let modifier = 1 + input.shift as u8 + 2 * input.alt as u8 + 4 * input.ctrl as u8;

    let cursor = |letter: char| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{letter}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };
    let tilde = |code: u8| -> Vec<u8> {
        if modifier > 1 { format!("\x1b[{code};{modifier}~").into_bytes() } else { format!("\x1b[{code}~").into_bytes() }
    };

    let special = match input.key {
        "up" => Some(cursor('A')),
        "down" => Some(cursor('B')),
        "right" => Some(cursor('C')),
        "left" => Some(cursor('D')),
        "home" => Some(cursor('H')),
        "end" => Some(cursor('F')),
        "insert" => Some(tilde(2)),
        "delete" => Some(tilde(3)),
        "pageup" => Some(tilde(5)),
        "pagedown" => Some(tilde(6)),
        "f1" => Some(b"\x1bOP".to_vec()),
        "f2" => Some(b"\x1bOQ".to_vec()),
        "f3" => Some(b"\x1bOR".to_vec()),
        "f4" => Some(b"\x1bOS".to_vec()),
        "f5" => Some(tilde(15)),
        "f6" => Some(tilde(17)),
        "f7" => Some(tilde(18)),
        "f8" => Some(tilde(19)),
        "f9" => Some(tilde(20)),
        "f10" => Some(tilde(21)),
        "f11" => Some(tilde(23)),
        "f12" => Some(tilde(24)),
        _ => None,
    };
    if special.is_some() {
        return special;
    }

    let base: Vec<u8> = match input.key {
        "enter" => b"\r".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "tab" if input.shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => b"\t".to_vec(),
        "backspace" if input.ctrl => b"\x08".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "space" if input.ctrl => vec![0],
        "space" => b" ".to_vec(),
        key if input.ctrl => vec![ctrl_byte(key)?],
        key => {
            // With Alt the typed char is macOS's Option-composed one; the terminal wants the
            // plain key behind an ESC.
            if input.alt {
                let mut chars = key.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else { return None };
                let c = if input.shift { c.to_ascii_uppercase() } else { c };
                c.to_string().into_bytes()
            } else {
                input.key_char.filter(|text| !text.is_empty())?.as_bytes().to_vec()
            }
        },
    };
    if input.alt {
        let mut bytes = vec![0x1b];
        bytes.extend(base);
        Some(bytes)
    } else {
        Some(base)
    }
}

/// Ctrl+key as a C0 control byte: Ctrl+A is 0x01, Ctrl+[ is ESC, Ctrl+? is DEL.
fn ctrl_byte(key: &str) -> Option<u8> {
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: &str) -> KeyInput<'_> {
        KeyInput { key, key_char: Some(key), ..Default::default() }
    }

    fn bytes(input: KeyInput) -> Option<Vec<u8>> {
        key_to_bytes(&input, false)
    }

    #[test]
    fn printable_uses_the_typed_text() {
        assert_eq!(bytes(key("a")), Some(b"a".to_vec()));
        let shifted = KeyInput { key: "a", key_char: Some("A"), shift: true, ..Default::default() };
        assert_eq!(bytes(shifted), Some(b"A".to_vec()));
        let unicode = KeyInput { key: "e", key_char: Some("é"), ..Default::default() };
        assert_eq!(bytes(unicode), Some("é".as_bytes().to_vec()));
    }

    #[test]
    fn key_to_bytes_maps_editing_navigation_modifiers_and_shortcuts() {
        let cases: &[(KeyInput<'_>, bool, Option<&[u8]>)] = &[
            // Editing keys
            (KeyInput { key: "enter", ..Default::default() }, false, Some(b"\r")),
            (KeyInput { key: "backspace", ..Default::default() }, false, Some(&[0x7f])),
            (KeyInput { key: "tab", ..Default::default() }, false, Some(b"\t")),
            (KeyInput { key: "tab", shift: true, ..Default::default() }, false, Some(b"\x1b[Z")),
            (KeyInput { key: "escape", ..Default::default() }, false, Some(&[0x1b])),
            (KeyInput { key: "delete", ..Default::default() }, false, Some(b"\x1b[3~")),
            (KeyInput { key: "space", key_char: Some(" "), ..Default::default() }, false, Some(b" ")),
            // Arrows and app cursor mode
            (KeyInput { key: "up", ..Default::default() }, false, Some(b"\x1b[A")),
            (KeyInput { key: "up", ..Default::default() }, true, Some(b"\x1bOA")),
            (KeyInput { key: "left", ..Default::default() }, false, Some(b"\x1b[D")),
            (KeyInput { key: "right", ctrl: true, ..Default::default() }, true, Some(b"\x1b[1;5C")),
            // Navigation keys
            (KeyInput { key: "home", ..Default::default() }, false, Some(b"\x1b[H")),
            (KeyInput { key: "home", ..Default::default() }, true, Some(b"\x1bOH")),
            (KeyInput { key: "end", ..Default::default() }, false, Some(b"\x1b[F")),
            (KeyInput { key: "pageup", ..Default::default() }, false, Some(b"\x1b[5~")),
            (KeyInput { key: "pagedown", ..Default::default() }, false, Some(b"\x1b[6~")),
            // Control letters
            (KeyInput { key: "c", ctrl: true, ..Default::default() }, false, Some(&[0x03])),
            (KeyInput { key: "a", ctrl: true, ..Default::default() }, false, Some(&[0x01])),
            (KeyInput { key: "[", ctrl: true, ..Default::default() }, false, Some(&[0x1b])),
            (KeyInput { key: "space", ctrl: true, ..Default::default() }, false, Some(&[0])),
            // Alt prefixes escape
            (KeyInput { key: "b", key_char: Some("∫"), alt: true, ..Default::default() }, false, Some(b"\x1bb")),
            (KeyInput { key: "backspace", alt: true, ..Default::default() }, false, Some(b"\x1b\x7f")),
            (KeyInput { key: "x", ctrl: true, alt: true, ..Default::default() }, false, Some(&[0x1b, 0x18])),
            // Platform shortcuts stay with the app
            (KeyInput { key: "t", key_char: Some("t"), platform: true, ..Default::default() }, false, None),
        ];
        for (input, app_cursor, want) in cases {
            assert_eq!(key_to_bytes(input, *app_cursor), want.map(|s| s.to_vec()), "{input:?} app_cursor={app_cursor}");
        }
    }
}
