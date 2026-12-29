//! Which addresses a design version may use: a `#fragment` in the same document, or a file in
//! the version's own `assets/` folder. Nothing with a scheme, nothing from the root, nothing
//! that climbs out of the folder, and no network.

/// What else an address may be, beside a fragment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Allowed {
    /// Only `#fragment` (a link, an SVG `<use>`).
    Fragment,
    /// A fragment, a file under `assets/`, or a raster image as a `data:` address.
    Asset,
}

/// Raster images a `data:` address may hold. Never SVG or HTML.
const DATA_IMAGES: &[&str] = &["data:image/png", "data:image/jpeg", "data:image/jpg", "data:image/gif", "data:image/webp", "data:image/avif"];

/// Whether `value` (decoded, as the browser would read it) is an address [`Allowed`] here.
pub(super) fn local_ref(value: &str, allowed: Allowed) -> bool {
    let value = value.trim_matches(|ch: char| ch.is_ascii_whitespace());
    if value.is_empty() || value.chars().any(|ch| ch.is_control() || ch == '\\') {
        return false;
    }
    if value.starts_with('#') {
        return true;
    }
    if allowed == Allowed::Fragment {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if let Some(kind) = DATA_IMAGES.iter().find(|kind| lower.starts_with(**kind)) {
        return matches!(lower.as_bytes().get(kind.len()), Some(b';' | b','));
    }
    asset_path(value).is_some()
}

/// The path under `assets/` that `value` names (`assets/a.png`, `./assets/icons.svg#star`),
/// with its fragment dropped and percent-escapes decoded; None for anything else.
pub(super) fn asset_path(value: &str) -> Option<String> {
    let path = value.split_once('#').map_or(value, |(path, _)| path);
    let path = path.strip_prefix("./").unwrap_or(path);
    if path.contains(['?', ':', '\\']) || path.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path)?;
    if decoded.chars().any(|ch| ch.is_control() || matches!(ch, '\\' | ':' | '?' | '#')) {
        return None;
    }
    let mut parts = decoded.split('/');
    if parts.next() != Some("assets") {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() || rest.iter().any(|part| part.is_empty() || *part == "." || *part == ".." || part.starts_with('.')) {
        return None;
    }
    Some(decoded)
}

/// `%xx` escapes decoded, as UTF-8; None when an escape is broken or the bytes aren't text.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::{Allowed, asset_path, local_ref};

    #[test]
    fn only_fragments_and_the_versions_own_assets() {
        for good in ["#top", "assets/a.png", "./assets/img/b c.jpg", "assets/icons.svg#star", "assets/%E2%98%85.png", " assets/a.png ", "data:image/png;base64,iVBORw0KGgo="] {
            assert!(local_ref(good, Allowed::Asset), "{good}");
        }
        for bad in [
            "https://example.com/a.png",
            "http://example.com",
            "//example.com/a.png",
            "/assets/a.png",
            "\\\\server\\share",
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "data:image/svg+xml,<svg onload=alert(1)>",
            "data:image/pngx,abc",
            "assets/../secret",
            "assets/%2e%2e/secret",
            "assets/%2F..%2F..%2Fsecret",
            "assets/.hidden",
            "assets//a.png",
            "assets/",
            "other/a.png",
            "a.png",
            "assets/a.png?x=1",
            "assets/a%00.png",
            "assets/a%zz.png",
            "",
            "   ",
        ] {
            assert!(!local_ref(bad, Allowed::Asset), "{bad}");
        }
        assert!(local_ref("#x", Allowed::Fragment));
        assert!(!local_ref("assets/a.png", Allowed::Fragment));
        assert_eq!(asset_path("./assets/a%20b.png#x").as_deref(), Some("assets/a b.png"));
    }
}
