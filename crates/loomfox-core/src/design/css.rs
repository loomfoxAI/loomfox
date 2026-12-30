//! Cleaning the CSS in a design version: a `<style>` sheet, a `style` attribute, or an SVG
//! paint attribute (`fill="url(#g)"`). The text is read as CSS tokens the way a browser reads
//! it (`cssparser`, after the same preprocessing), and only what fails is cut out of the source
//! text: a reference to anything but a local asset or a `#fragment` becomes `none`, an
//! `@import` or `@namespace` becomes an empty comment. Cleaning runs again until nothing more
//! changes. What is kept is the text as written, never decoded tokens written out again.

use cssparser::{ParseError, Parser, Token};

use super::url::{Allowed, local_ref};

/// What [`clean`] took out, in words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Cut {
    pub urls: usize,
    pub imports: usize,
    pub functions: usize,
}

/// Functions whose arguments are image addresses: only local ones, `type()` and resolutions.
const IMAGE_SETS: &[&str] = &["image-set", "-webkit-image-set", "image", "cross-fade", "-webkit-cross-fade"];
/// Functions that take an address like `url()` does.
const URLS: &[&str] = &["url", "src"];
/// Functions with no place in a still design.
const REFUSED: &[&str] = &["expression", "element", "-moz-element", "paint"];
/// How deep blocks may nest before the sheet is dropped.
const DEPTH: usize = 64;
/// How many times cleaning may run before a sheet that keeps changing is dropped.
const PASSES: usize = 4;

/// Byte ranges to replace, and with what.
type Cuts = Vec<(usize, usize, &'static str)>;

/// The colours a sheet names as custom properties on `:root` or `html` (`--green-600: #2f7d6d`),
/// in the order written: each property's name and its colour as `#rrggbb`. A value that is no
/// plain colour (`var(--x)`, a gradient, a see-through colour) is skipped.
pub(super) fn root_colours(css: &str) -> Vec<(String, String)> {
    let mut parser = Parser::new(css);
    let mut out = Vec::new();
    loop {
        let start = parser.position();
        // A rule's selectors run to its block; a statement at-rule (`@charset`) to its `;`.
        let block = loop {
            match parser.next() {
                Ok(Token::CurlyBracketBlock) => break true,
                Ok(Token::Semicolon) => break false,
                Ok(_) => {},
                Err(_) => return out,
            }
        };
        if !block {
            continue;
        }
        let mut prelude = parser.slice_from(start).trim_end_matches('{').to_ascii_lowercase();
        while let Some(open) = prelude.find("/*") {
            let close = prelude[open..].find("*/").map_or(prelude.len(), |at| open + at + 2);
            prelude.replace_range(open..close, " ");
        }
        let root = !prelude.trim_start().starts_with('@')
            && prelude.split(',').any(|selector| matches!(selector.trim(), ":root" | "html"));
        if !root {
            continue;
        }
        let _ = parser.parse_nested_block(|block| -> Result<(), ParseError<()>> {
            while !block.is_exhausted() {
                let declaration = block.parse_until_after(cssparser::Delimiter::Semicolon, |each| -> Result<_, ParseError<()>> {
                    let name = match each.next()? {
                        Token::Ident(name) if name.starts_with("--") => name.to_string(),
                        _ => return Err(ParseError::unexpected_token()),
                    };
                    each.expect_colon()?;
                    let value = each.position();
                    while each.next().is_ok() {}
                    Ok((name, each.slice_from(value).trim().to_string()))
                });
                if let Ok((name, value)) = declaration
                    && let Some(hex) = plain_colour(&value)
                {
                    out.push((name, hex));
                }
            }
            Ok(())
        });
    }
}

/// `value` as `#rrggbb` when it is an opaque colour written as hex, `rgb()`, `white` or `black`.
fn plain_colour(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.strip_suffix("!important").map(str::trim).unwrap_or(&value);
    if let Some(digits) = value.strip_prefix('#') {
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let long: String = match digits.len() {
            3 | 4 => digits.chars().flat_map(|c| [c, c]).collect(),
            6 | 8 => digits.to_string(),
            _ => return None,
        };
        return (long.len() == 6 || long.ends_with("ff")).then(|| format!("#{}", &long[..6]));
    }
    match value {
        "white" => return Some("#ffffff".into()),
        "black" => return Some("#000000".into()),
        _ => {},
    }
    let inner = value.strip_prefix("rgba(").or_else(|| value.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|part| !part.is_empty()).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    if let Some(alpha) = parts.get(3) {
        let opaque = match alpha.strip_suffix('%') {
            Some(percent) => percent.parse::<f32>().ok() == Some(100.0),
            None => alpha.parse::<f32>().ok() == Some(1.0),
        };
        if !opaque {
            return None;
        }
    }
    let mut hex = String::from("#");
    for part in &parts[..3] {
        let n: f32 = part.parse().ok()?;
        if !(0.0..=255.0).contains(&n) {
            return None;
        }
        hex.push_str(&format!("{:02x}", n.round() as u8));
    }
    Some(hex)
}

/// `css` with every reference outside the version replaced by `none` and every `@import`
/// removed. Line ends are made `\n` and NUL `U+FFFD` first, as CSS reads them, and that text is
/// what is written. A `<` that could start a tag (`</style>`, `<img`) is written apart so the
/// sheet can't close its `<style>` ([`guard_tags`]); a sheet that still could is dropped.
pub(super) fn clean(css: &str) -> (String, Cut) {
    let mut text = css.replace("\r\n", "\n").replace(['\r', '\x0c'], "\n").replace('\0', "\u{fffd}");
    let mut total = Cut::default();
    for _ in 0..PASSES {
        let Some((out, cut)) = pass(&text) else { return dropped(total) };
        total.urls += cut.urls;
        total.imports += cut.imports;
        total.functions += cut.functions;
        if out == text {
            let out = guard_tags(&out);
            let lower = out.to_ascii_lowercase();
            let opens = out.as_bytes().windows(2).any(|pair| pair[0] == b'<' && (pair[1].is_ascii_alphabetic() || matches!(pair[1], b'/' | b'!' | b'?')));
            if opens || lower.contains("</style") {
                return dropped(total);
            }
            return (out, total);
        }
        text = out;
    }
    dropped(total)
}

fn dropped(cut: Cut) -> (String, Cut) {
    (String::new(), Cut { functions: cut.functions + 1, ..cut })
}

/// One reading of `css`: the text with what failed cut, or None when it nests too deep.
fn pass(css: &str) -> Option<(String, Cut)> {
    let mut parser = Parser::new(css);
    let mut cuts = Cuts::new();
    let mut cut = Cut::default();
    if !walk(&mut parser, &mut cuts, &mut cut, 0) {
        return None;
    }
    cuts.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(css.len());
    let mut last = 0;
    for (start, end, with) in cuts {
        if start < last {
            continue;
        }
        out.push_str(&css[last..start]);
        out.push_str(with);
        last = end;
    }
    out.push_str(&css[last..]);
    Some((out, cut))
}

fn at(parser: &Parser) -> usize {
    parser.position().byte_index()
}

/// Runs `check` over the block a function or bracket token just opened: what it says, or
/// None when the block can't be read (nested too deep), and then the sheet goes.
fn nested(parser: &mut Parser, check: impl FnOnce(&mut Parser) -> bool) -> Option<bool> {
    parser
        .parse_nested_block(|inner| {
            let said = check(inner);
            // The rest of the block, so it reads as read through.
            while inner.next_including_whitespace_and_comments().is_ok() {}
            Ok::<bool, ParseError<()>>(said)
        })
        .ok()
}

/// Every token at this level and in every block under it: Some(true) when read through, and
/// false or None when blocks nest past [`DEPTH`] or can't be read.
fn walk(parser: &mut Parser, cuts: &mut Cuts, cut: &mut Cut, depth: usize) -> bool {
    walk_level(parser, cuts, cut, depth).unwrap_or(false)
}

fn walk_level(parser: &mut Parser, cuts: &mut Cuts, cut: &mut Cut, depth: usize) -> Option<bool> {
    if depth > DEPTH {
        return Some(false);
    }
    loop {
        let start = at(parser);
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => return Some(true),
        };
        match token {
            Token::UnquotedUrl(url) => {
                if !unquoted_ok(&url) {
                    cuts.push((start, at(parser), "none"));
                    cut.urls += 1;
                }
            },
            Token::BadUrl(_) => {
                cuts.push((start, at(parser), "none"));
                cut.urls += 1;
            },
            Token::Function(name) => {
                let name = name.to_ascii_lowercase();
                if URLS.contains(&name.as_str()) {
                    if !nested(parser, url_argument)? {
                        cuts.push((start, at(parser), "none"));
                        cut.urls += 1;
                    }
                } else if IMAGE_SETS.contains(&name.as_str()) {
                    if !nested(parser, image_set)? {
                        cuts.push((start, at(parser), "none"));
                        cut.urls += 1;
                    }
                } else if REFUSED.contains(&name.as_str()) {
                    nested(parser, |_| true)?;
                    cuts.push((start, at(parser), "none"));
                    cut.functions += 1;
                } else {
                    if !nested(parser, |inner| walk(inner, cuts, cut, depth + 1))? {
                        return None;
                    }
                }
            },
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                if !nested(parser, |inner| walk(inner, cuts, cut, depth + 1))? {
                    return None;
                }
            },
            Token::AtKeyword(name) if name.eq_ignore_ascii_case("import") || name.eq_ignore_ascii_case("namespace") => {
                // To its `;` or past its block: the whole statement goes.
                loop {
                    match parser.next_including_whitespace_and_comments() {
                        Ok(Token::Semicolon) | Err(_) => break,
                        Ok(Token::CurlyBracketBlock) => {
                            nested(parser, |_| true)?;
                            break;
                        },
                        Ok(_) => {},
                    }
                }
                cuts.push((start, at(parser), "/**/"));
                cut.imports += 1;
            },
            _ => {},
        }
    }
}

/// An unquoted `url(…)`: a local asset, and no comment marks in it, which other readers of
/// the sheet could take for a comment.
fn unquoted_ok(url: &str) -> bool {
    !url.contains("/*") && !url.contains("*/") && local_ref(url, Allowed::Asset)
}

/// The inside of `url(` or `src(` with a quoted address: that one local address and nothing else.
fn url_argument(parser: &mut Parser) -> bool {
    let mut seen = false;
    loop {
        match parser.next_including_whitespace_and_comments() {
            Err(_) => return seen,
            Ok(Token::WhiteSpace(_) | Token::Comment(_)) => {},
            Ok(Token::QuotedString(value)) if !seen => {
                if !local_ref(value, Allowed::Asset) {
                    return false;
                }
                seen = true;
            },
            Ok(_) => return false,
        }
    }
}

/// The inside of `image-set(` and its kind: only local strings and `url()`s, `type("…")`,
/// resolutions (`1x`, `2dppx`) and commas. Anything else (`var()`, `calc()`, `attr()`, a
/// bracket) could hide an address.
fn image_set(parser: &mut Parser) -> bool {
    loop {
        let token = match parser.next_including_whitespace_and_comments() {
            Err(_) => return true,
            Ok(token) => token.clone(),
        };
        let ok = match token {
            Token::WhiteSpace(_) | Token::Comment(_) | Token::Comma | Token::Number { .. } | Token::Dimension { .. } => true,
            Token::QuotedString(value) => local_ref(&value, Allowed::Asset),
            Token::UnquotedUrl(value) => unquoted_ok(&value),
            Token::Function(name) if URLS.iter().any(|url| name.eq_ignore_ascii_case(url)) => nested(parser, url_argument) == Some(true),
            Token::Function(name) if name.eq_ignore_ascii_case("type") => nested(parser, type_argument) == Some(true),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
}

/// The inside of `type(`: one quoted string.
fn type_argument(parser: &mut Parser) -> bool {
    let mut seen = false;
    loop {
        match parser.next_including_whitespace_and_comments() {
            Err(_) => return seen,
            Ok(Token::WhiteSpace(_) | Token::Comment(_)) => {},
            Ok(Token::QuotedString(_)) if !seen => seen = true,
            Ok(_) => return false,
        }
    }
}

/// `css` with every `<` that a letter, `/`, `!` or `?` follows kept from reading as a tag: in a
/// string as the escape `\3c ` (the same text), elsewhere with a space after it (`400px< width`
/// still compares). Every other `<` stays, so `(width < 600px)` is untouched. A `<` after a
/// backslash is written as the escape too.
fn guard_tags(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    let mut quote: Option<char> = None;
    let mut comment = false;
    while let Some(ch) = chars.next() {
        let next = chars.peek().copied();
        if ch == '<' && next.is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?')) {
            out.push_str(if quote.is_some() { "\\3c " } else { "< " });
            continue;
        }
        out.push(ch);
        match (quote, ch) {
            (Some(_), '\\') => {
                push_escaped(&mut out, chars.next());
            },
            (Some(q), _) if ch == q || ch == '\n' => quote = None,
            (Some(_), _) => {},
            (None, '*') if comment && next == Some('/') => {
                comment = false;
                out.push('/');
                chars.next();
            },
            (None, _) if comment => {},
            (None, '/') if next == Some('*') => {
                comment = true;
                out.push('*');
                chars.next();
            },
            (None, '"' | '\'') => quote = Some(ch),
            (None, '\\') => {
                push_escaped(&mut out, chars.next());
            },
            _ => {},
        }
    }
    out
}

/// The character after a backslash, as written, except `<`, which becomes the hex escape of
/// the same character (`\3c `) so no `<` follows a backslash.
fn push_escaped(out: &mut String, escaped: Option<char>) {
    match escaped {
        Some('<') => out.push_str("3c "),
        Some(ch) => out.push(ch),
        None => {},
    }
}

/// `css` with each address in it that `map` gives another for written as that one: every
/// quoted string (as in `url("…")`, `src("…")` and `image-set("…")`) and every unquoted
/// `url(…)`, read as tokens with their escapes decoded. Written back quoted, with `"`, `\` and
/// line ends escaped. A sheet nested too deep to read comes back as it was. This only moves
/// addresses: it checks nothing, so whatever it gives a version is cleaned after it.
pub(super) fn map_addresses(css: &str, map: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut parser = Parser::new(css);
    let mut swaps: Vec<(usize, usize, String)> = Vec::new();
    if !map_level(&mut parser, &mut swaps, map, 0) {
        return css.to_string();
    }
    swaps.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(css.len());
    let mut last = 0;
    for (start, end, with) in swaps {
        if start < last {
            continue;
        }
        out.push_str(&css[last..start]);
        out.push_str(&with);
        last = end;
    }
    out.push_str(&css[last..]);
    out
}

fn map_level(parser: &mut Parser, swaps: &mut Vec<(usize, usize, String)>, map: &mut dyn FnMut(&str) -> Option<String>, depth: usize) -> bool {
    if depth > DEPTH {
        return false;
    }
    loop {
        let start = at(parser);
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => return true,
        };
        match token {
            Token::QuotedString(value) => {
                if let Some(with) = map(&value) {
                    swaps.push((start, at(parser), quoted_css(&with)));
                }
            },
            Token::UnquotedUrl(value) => {
                if let Some(with) = map(&value) {
                    swaps.push((start, at(parser), format!("url({})", quoted_css(&with))));
                }
            },
            Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                let read = parser.parse_nested_block(|inner| {
                    let said = map_level(inner, swaps, map, depth + 1);
                    while inner.next_including_whitespace_and_comments().is_ok() {}
                    Ok::<bool, ParseError<()>>(said)
                });
                if read != Ok(true) {
                    return false;
                }
            },
            _ => {},
        }
    }
}

/// `text` as a CSS string in double quotes.
fn quoted_css(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\22 "),
            '\\' => out.push_str("\\5c "),
            '\n' => out.push_str("\\a "),
            '<' => out.push_str("\\3c "),
            ch if ch.is_control() => {},
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::{clean, map_addresses};

    #[test]
    fn addresses_are_moved_wherever_css_holds_them() {
        let mut map = |value: &str| (value == "assets/a.png").then(|| "data:image/png;base64,AA==".to_string());
        let css = r#"a{background:url(assets/a.png)} b{background:url("assets/a.png")} c{background-image:image-set("assets/\61 .png" 1x)} d{content:"x"}"#;
        let out = map_addresses(css, &mut map);
        assert_eq!(out.matches("data:image/png;base64,AA==").count(), 3, "{out}");
        assert!(out.contains(r#"content:"x""#));
        assert_eq!(map_addresses("a{b:url(\"x\")}", &mut |_| Some("q\"</style>".into())), "a{b:url(\"q\\22 \\3c /style>\")}");
    }

    fn cleaned(css: &str) -> String {
        clean(css).0
    }

    #[test]
    fn keeps_local_assets_fragments_and_plain_css() {
        let css = ".a { color: red; background: url(assets/bg.png) no-repeat; }\n.b { fill: url(#grad); background-image: url(\"./assets/x y.jpg\"); }";
        assert_eq!(cleaned(css), css);
        assert_eq!(clean(css).1, super::Cut::default());
    }

    #[test]
    fn cuts_remote_and_odd_urls() {
        assert_eq!(cleaned("a{background:url(https://evil.example/x.png)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:url( '//evil.example/x' )}"), "a{background:none}");
        assert_eq!(cleaned("a{background:URL(\"http://e/x\") red}"), "a{background:none red}");
        assert_eq!(cleaned("a{background:url(/etc/passwd)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:url(assets/../../secret.png)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:url(assets/%2e%2e/x.png)}"), "a{background:none}");
        // A bad url token runs to the first `)`, as a browser reads it.
        assert_eq!(cleaned("a{background:url(javascript:alert(1))}"), "a{background:none)}");
        assert_eq!(cleaned("a{b:url(file:///x)}"), "a{b:none}");
    }

    #[test]
    fn sees_through_escapes() {
        // `\75rl` is `url`, `\3a` a colon.
        assert_eq!(cleaned("a{background:\\75rl(https://e/x)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:u\\rl(https://e/x)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:url(https\\3a //e/x)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:url(\"ht\\74ps://e/x\")}"), "a{background:none}");
    }

    #[test]
    fn removes_imports_and_odd_functions() {
        assert_eq!(cleaned("@import url(https://e/a.css);\nb{c:d}"), "/**/\nb{c:d}");
        assert_eq!(cleaned("@IMPORT 'x.css' screen; b{c:d}"), "/**/ b{c:d}");
        assert_eq!(cleaned("@\\69mport 'x.css'; b{c:d}"), "/**/ b{c:d}");
        assert_eq!(cleaned("@media print{@import 'x.css';a{b:c}}"), "@media print{/**/a{b:c}}");
        assert_eq!(cleaned("@namespace svg url(https://e/ns);"), "/**/");
        assert_eq!(cleaned("a{width:expression(alert(1))}"), "a{width:none}");
        assert_eq!(cleaned("a{background:image-set(\"https://e/a.png\" 1x, 'assets/b.png' 2x)}"), "a{background:none}");
        assert_eq!(cleaned("a{background:image-set('assets/a.png' 1x)}"), "a{background:image-set('assets/a.png' 1x)}");
        assert_eq!(cleaned("a{background:-webkit-image-set(url(https://e/a.png) 1x)}"), "a{background:none}");
        assert_eq!(cleaned("@font-face{font-family:F;src:url(https://e/f.woff2)}"), "@font-face{font-family:F;src:none}");
    }

    #[test]
    fn a_sheet_cant_close_its_style_element() {
        let out = cleaned("a{content:\"</style><img src=x onerror=alert(1)>\"} </style><script>/*<!--*/");
        assert!(!out.contains("</") && !out.contains("<img") && !out.contains("<s") && !out.contains("<!"), "{out}");
        assert!(out.contains("content:\"\\3c /style>\\3c img"), "{out}");
        // Cleaning twice changes nothing more.
        assert_eq!(cleaned(&out), out);
    }

    #[test]
    fn a_backslash_cant_carry_a_tag_through() {
        // Cutting the @import joins `\<` to `/style>`.
        let (out, _) = clean("\\<@import 'x';/style>\\<img src=x onerror=alert(1)>");
        assert!(!out.contains("</") && !out.contains("<img"), "{out}");
        assert_eq!(cleaned(&out), out);
        assert_eq!(cleaned("a{content:\"\\<b\"}"), "a{content:\"\\3c b\"}");
    }

    #[test]
    fn a_removed_statement_never_joins_its_neighbours() {
        for css in ["u@import;rl(https://e/x)", "a{b:u@import;rl(https://e/x)}", "a{b:c(u@import 'x';rl(https://e/x))}"] {
            let out = cleaned(css);
            assert!(out.contains("u/**/rl("), "{css} -> {out}");
            assert_eq!(cleaned(&out), out, "{css}");
        }
    }

    #[test]
    fn tokens_are_read_as_a_browser_reads_them() {
        // A number with a unit, a hash and an at-name are one token each: the `(` after them
        // opens a plain block, and nothing in it is an address.
        for css in ["a{b:1url(https://e/x)}", "a{b:#url(https://e/x)}", "a{b:-url(https://e/x)}"] {
            assert_eq!(cleaned(css), css, "{css}");
        }
        // An address inside any block or function is still checked.
        assert_eq!(cleaned("a{b:calc(1px + 2px) c(url(https://e/x))}"), "a{b:calc(1px + 2px) c(none)}");
        assert_eq!(cleaned("a{--u:url(https://e/x)}"), "a{--u:none}");
        assert_eq!(cleaned("a{b:src(\"https://e/x\")}"), "a{b:none}");
        // NUL is read as U+FFFD, and that is what is written.
        assert_eq!(cleaned("a{b:c\0}"), "a{b:c\u{fffd}}");
    }

    #[test]
    fn an_unquoted_address_holds_no_comment_marks() {
        assert_eq!(cleaned("a{b:url(assets/a/*x*/.png)}"), "a{b:none}");
        assert_eq!(cleaned("a{b:url(assets/a*/.png)}"), "a{b:none}");
        assert_eq!(cleaned("a{b:image-set(url(assets/a/*.png) 1x)}"), "a{b:none}");
        assert_eq!(cleaned("a{b:url(\"assets/a.png\")}"), "a{b:url(\"assets/a.png\")}");
    }

    #[test]
    fn a_sheet_too_deep_to_read_is_dropped() {
        let deep = format!("a{{b:{}url(https://e/x){}}}", "c(".repeat(100), ")".repeat(100));
        assert_eq!(cleaned(&deep), "");
    }

    #[test]
    fn range_media_queries_still_compare() {
        assert_eq!(cleaned("@media (width < 600px){a{b:c}}"), "@media (width < 600px){a{b:c}}");
        assert_eq!(cleaned("@media (400px<width){a{b:c}}"), "@media (400px< width){a{b:c}}");
        assert_eq!(cleaned("@media (400px<=width<=700px){}"), "@media (400px<=width<=700px){}");
    }

    #[test]
    fn image_sets_hold_only_local_images() {
        for css in [
            "a{b:image-set(\"https://e/x.png\" 1x)}",
            "a{b:image-set(\"assets/a.png\" calc(1x), \"https://e/x.png\" 2x)}",
            "a{--u:\"https://e/x.png\";b:image-set(var(--u) 1x)}",
            "a{b:image-set((\"https://e/x.png\") 1x)}",
            "a{b:image-set(\"assets/a.png\" 1x, attr(data-u) 2x)}",
        ] {
            let out = cleaned(css);
            assert!(out.ends_with("b:none}"), "{css} -> {out}");
        }
        let fine = "a{b:image-set(\"assets/a.webp\" type(\"image/webp\") 1x, url(assets/a.png) 2dppx)}";
        assert_eq!(cleaned(fine), fine);
    }

    #[test]
    fn line_ends_are_read_as_css_reads_them() {
        // A backslash before CRLF continues the string; the URL after it is still checked.
        let out = cleaned("a{content:\"x\\\r\n\";b:url(https://e/x)}");
        assert!(out.contains("b:none"), "{out}");
        assert_eq!(cleaned("a{\r\nb:c}\x0c"), "a{\nb:c}\n");
    }

    #[test]
    fn strings_and_comments_hide_nothing() {
        assert_eq!(cleaned("a{content:'url(https://e/x)'}"), "a{content:'url(https://e/x)'}");
        assert_eq!(cleaned("/* url(https://e/x) */a{}"), "/* url(https://e/x) */a{}");
        assert_eq!(cleaned("a{b:url(https://e/x"), "a{b:none");
    }
}
