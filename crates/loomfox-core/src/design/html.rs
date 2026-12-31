//! A design version's HTML: cleaned on every save and every read, given layer ids, and listed
//! as layers.
//!
//! Cleaning parses the document as a browser would (html5ever) and keeps only what is on the
//! lists below: known elements and attributes, inline styles and `<style>` sheets
//! ([`super::css`]), and addresses inside the version ([`super::url`]). Scripts, event handlers,
//! frames, forms that go anywhere and every network address are dropped. An element that is not
//! on the lists but harmless (`<font>`, a custom tag) is unwrapped: its children stay.

use std::collections::{BTreeMap, HashSet};

use dom_query::{Document, NodeRef};

use super::css;
use super::url::{Allowed, local_ref};

/// The attribute that names a layer.
pub const LAYER_ATTR: &str = "data-lf-id";

/// Elements kept as they are (lowercase; SVG's own names lowercased too).
const ELEMENTS: &[&str] = &[
    "html", "head", "body", "title", "style", "meta", "div", "span", "p", "a", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol",
    "li", "dl", "dt", "dd", "img", "picture", "source", "button", "input", "label", "textarea", "select", "option", "optgroup",
    "form", "fieldset", "legend", "section", "header", "footer", "nav", "main", "article", "aside", "figure", "figcaption",
    "table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption", "colgroup", "col", "strong", "em", "b", "i", "u", "s",
    "small", "br", "hr", "blockquote", "code", "pre", "sup", "sub", "mark", "abbr", "q", "time", "address", "details",
    "summary", "progress", "meter", "kbd", "samp", "var", "del", "ins", "wbr", "bdi", "bdo", "dfn", "data", "ruby", "rt",
    "rp", "output", "dialog", "hgroup", "menu", "search",
    // SVG
    "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan", "textpath", "defs",
    "lineargradient", "radialgradient", "stop", "clippath", "mask", "symbol", "use", "desc", "pattern", "marker", "image",
    "filter", "feblend", "fecolormatrix", "fecomponenttransfer", "fecomposite", "fedropshadow", "feflood", "fefunca",
    "fefuncb", "fefuncg", "fefuncr", "fegaussianblur", "femerge", "femergenode", "feoffset", "femorphology", "fetile",
];

/// Elements removed with everything in them.
const DROPPED: &[&str] = &[
    "script", "iframe", "frame", "frameset", "object", "embed", "applet", "noscript", "noembed", "noframes", "template",
    "base", "link", "portal", "foreignobject", "animate", "animatemotion", "animatetransform", "set", "discard", "math",
    "param", "audio", "video", "track", "canvas", "slot", "xmp", "plaintext", "listing", "fencedframe", "handler",
];

/// Attributes kept on any element (lowercase), besides `data-*` and `aria-*`.
const ATTRIBUTES: &[&str] = &[
    "id", "class", "style", "title", "lang", "dir", "hidden", "tabindex", "role", "translate", "alt", "width", "height",
    "loading", "decoding", "sizes", "media", "type", "name", "value", "placeholder", "disabled", "checked", "selected",
    "readonly", "required", "multiple", "min", "max", "step", "maxlength", "minlength", "rows", "cols", "for", "colspan",
    "rowspan", "scope", "headers", "span", "start", "reversed", "open", "datetime", "label", "autocomplete", "inputmode",
    "pattern", "size", "wrap", "list", "high", "low", "optimum", "align", "valign", "border", "cellpadding", "cellspacing",
    "nowrap", "charset", "content", "href", "src", "srcset",
    // SVG
    "xmlns", "version", "viewbox", "preserveaspectratio", "d", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry",
    "fx", "fy", "fr", "points", "fill", "fill-opacity", "fill-rule", "stroke", "stroke-width", "stroke-linecap",
    "stroke-linejoin", "stroke-dasharray", "stroke-dashoffset", "stroke-opacity", "stroke-miterlimit", "opacity",
    "transform", "transform-origin", "gradientunits", "gradienttransform", "spreadmethod", "offset", "stop-color",
    "stop-opacity", "clip-path", "clip-rule", "clippathunits", "mask", "maskunits", "maskcontentunits", "patternunits",
    "patterncontentunits", "patterntransform", "font-family", "font-size", "font-weight", "font-style", "text-anchor",
    "dominant-baseline", "alignment-baseline", "letter-spacing", "word-spacing", "text-decoration", "dx", "dy", "rotate",
    "textlength", "lengthadjust", "visibility", "display", "overflow", "filter", "filterunits", "primitiveunits",
    "stddeviation", "in", "in2", "result", "mode", "operator", "k1", "k2", "k3", "k4", "values", "tablevalues",
    "slope", "intercept", "amplitude", "exponent", "flood-color", "flood-opacity", "lighting-color",
    "color-interpolation-filters", "markerwidth", "markerheight", "refx", "refy", "orient", "markerunits", "marker-start",
    "marker-mid", "marker-end", "vector-effect", "paint-order", "shape-rendering", "startoffset", "method", "spacing",
    "pathlength", "radius", "color",
];

/// Attributes read as CSS (a paint server: `fill="url(#g)"`), so their addresses are checked.
pub(super) const CSS_VALUED: &[&str] = &["style", "fill", "stroke", "clip-path", "mask", "filter", "marker-start", "marker-mid", "marker-end"];

/// Elements that are no layer: nothing to see or select.
const NOT_LAYERS: &[&str] = &["br", "wbr", "style", "title", "meta"];

/// A cleaned document, and what was taken out of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub html: String,
    /// What was removed, in words, each once: "2 × script element".
    pub removed: Vec<String>,
}

/// One layer of a version: an element with a layer id.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Layer {
    pub id: String,
    /// Its tag, lowercase.
    pub tag: String,
    /// Its own text (an image's alt text), whitespace folded, at most [`SNIPPET`] characters.
    pub text: String,
    /// The nearest layer it is in.
    pub parent: Option<String>,
    /// Locked itself (a layer in a locked one is locked too, though not marked).
    pub locked: bool,
}

/// How long a layer's text snippet is at most, in characters.
pub const SNIPPET: usize = 60;

/// `html` cleaned (see the module's description). Cleaning what was cleaned changes nothing.
///
/// The result is always UTF-8 and says so: every `<meta charset>` it had is removed and one
/// `<meta charset="utf-8">` is written first in its `<head>`. Whatever shows a version must
/// serve it as UTF-8 too (`text/html; charset=utf-8`), never letting the document choose.
pub fn clean(html: &str) -> Cleaned {
    let document = Document::from(without_controls(html).as_str());
    let mut removed = Removed::default();
    clean_document(&document, &mut removed);
    Cleaned { html: document.html().to_string(), removed: removed.words() }
}

/// `html` cleaned and with a layer id on every element that is a layer: what a save writes.
/// Ids already there that are well formed and not used before are kept; the others, and every
/// element that has none, get one made from where the element is, so the same document always
/// gets the same ids, and saving it again changes nothing.
pub fn prepare(html: &str) -> Cleaned {
    let document = Document::from(without_controls(html).as_str());
    let mut removed = Removed::default();
    clean_document(&document, &mut removed);
    assign_ids(&document);
    Cleaned { html: document.html().to_string(), removed: removed.words() }
}

/// The layers of `html` (a saved version), in document order.
pub fn layers(html: &str) -> Vec<Layer> {
    let document = Document::from(html);
    let Some(body) = document.body() else { return Vec::new() };
    let mut out = Vec::new();
    for node in body.descendants() {
        let Some(id) = node.attr(LAYER_ATTR).map(|id| id.to_string()) else { continue };
        if !node.is_element() || !well_formed(&id) {
            continue;
        }
        let tag = tag_of(&node);
        let text = if tag == "img" { node.attr("alt").map(|alt| alt.to_string()).unwrap_or_default() } else { node.immediate_text().to_string() };
        let parent = node.ancestors(None).into_iter().find_map(|up| up.attr(LAYER_ATTR).map(|id| id.to_string()).filter(|id| well_formed(id)));
        let locked = node.has_attr(super::edit::LOCKED_ATTR);
        out.push(Layer { id, tag, text: snippet(&text), parent, locked });
    }
    out
}

/// A colour the design names (a custom property on `:root`), as Properties shows it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ColourToken {
    /// "Green 600", for `--green-600`.
    pub name: String,
    /// `#rrggbb`, lowercase.
    pub hex: String,
}

/// The colours `html` (a saved version) names in its `<style>` sheets, first name first for a
/// colour named twice.
pub fn colour_tokens(html: &str) -> Vec<ColourToken> {
    let document = Document::from(html);
    let mut out: Vec<ColourToken> = Vec::new();
    for sheet in document.select("style").nodes() {
        for (property, hex) in css::root_colours(&sheet.text()) {
            let name = token_name(&property);
            if !name.is_empty() && !out.iter().any(|token| token.hex == hex) {
                out.push(ColourToken { name, hex });
            }
        }
    }
    out
}

/// A custom property's name in words: `--green-600` is "Green 600", `--color-brand_ink` is
/// "Brand ink".
pub fn token_name(property: &str) -> String {
    let bare = property.trim_start_matches('-');
    let lower = bare.to_ascii_lowercase();
    let bare = ["color-", "colour-", "clr-"].iter().find(|prefix| lower.starts_with(*prefix)).map_or(bare, |prefix| &bare[prefix.len()..]);
    let words: Vec<&str> = bare.split(['-', '_']).filter(|word| !word.is_empty()).collect();
    let mut name = words.join(" ");
    if let Some(first) = name.get(..1) {
        name = first.to_uppercase() + &name[1..];
    }
    name
}

fn snippet(text: &str) -> String {
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.chars().count() <= SNIPPET {
        return folded;
    }
    let mut cut: String = folded.chars().take(SNIPPET - 1).collect();
    cut.push('…');
    cut
}

/// Whether `id` may be a layer id: 1 to 64 ASCII letters, digits, `-` and `_`.
pub fn well_formed(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

/// What cleaning took out, counted by kind.
#[derive(Default)]
struct Removed(BTreeMap<String, usize>);

impl Removed {
    fn note(&mut self, what: impl Into<String>) {
        *self.0.entry(what.into()).or_default() += 1;
    }

    fn words(self) -> Vec<String> {
        self.0.into_iter().map(|(what, n)| if n == 1 { what } else { format!("{n} × {what}") }).collect()
    }
}

pub(super) fn tag_of(node: &NodeRef) -> String {
    node.qual_name_ref().map(|name| name.local.to_ascii_lowercase()).map(|local| local.to_string()).unwrap_or_default()
}

/// `text` without C0 control characters other than tab, line feed and carriage return; a
/// form feed (white space to HTML) becomes a space, so nothing joins.
fn without_controls(text: &str) -> String {
    text.chars().filter_map(|ch| match ch {
        '\t' | '\n' | '\r' => Some(ch),
        '\x0c' => Some(' '),
        ch if ch.is_ascii_control() => None,
        ch => Some(ch),
    }).collect()
}

fn clean_document(document: &Document, removed: &mut Removed) {
    let root = document.root();
    for node in root.descendants() {
        // Already taken out with an element around it.
        if !attached(&node) {
            continue;
        }
        if node.is_comment() {
            node.remove_from_parent();
            continue;
        }
        if node.is_element() {
            clean_element(&node, removed);
        } else if node.is_text() {
            // A character reference (`&#27;`) can still make a control character.
            let text = node.text().to_string();
            let plain = without_controls(&text);
            if plain != text {
                node.set_text(plain.as_str());
            }
        } else if !node.is_doctype() {
            node.remove_from_parent();
        }
    }
    if let Some(head) = document.head() {
        head.prepend_html(r#"<meta charset="utf-8">"#);
    }
}

/// Whether `node` is still in the document.
fn attached(node: &NodeRef) -> bool {
    node.ancestors(None).last().is_some_and(|top| top.is_document()) || node.is_document()
}

fn clean_element(node: &NodeRef, removed: &mut Removed) {
    let tag = tag_of(node);
    if DROPPED.contains(&tag.as_str()) {
        removed.note(format!("{tag} element"));
        node.remove_from_parent();
        return;
    }
    if !ELEMENTS.contains(&tag.as_str()) {
        if let Some(first) = node.first_child() {
            node.insert_siblings_before(&first);
        }
        node.remove_from_parent();
        return;
    }
    if tag == "meta" && node.has_attr("charset") {
        // The one written first in `<head>` takes its place (see [`clean`]).
        if node.attr("charset").is_none_or(|charset| !charset.trim().eq_ignore_ascii_case("utf-8")) {
            removed.note("meta charset");
        }
        node.remove_from_parent();
        return;
    }
    if tag == "meta" && node.attr("name").is_none_or(|name| !name.eq_ignore_ascii_case("viewport")) {
        removed.note("meta element");
        node.remove_from_parent();
        return;
    }
    clean_attributes(node, &tag, removed);
    if tag == "style" {
        // Only its own text is the sheet: elements in it (an SVG `<style>` can hold them) go,
        // and what is left is written back as one text.
        let mut text = String::new();
        for child in node.children() {
            if child.is_text() {
                text.push_str(&without_controls(&child.text()));
            } else if child.is_element() {
                removed.note("element in a style sheet");
            }
        }
        let (sheet, cut) = css::clean(&text);
        note_css(&cut, removed);
        node.set_text(sheet.as_str());
    }
}

fn note_css(cut: &css::Cut, removed: &mut Removed) {
    for _ in 0..cut.urls {
        removed.note("outside address in CSS");
    }
    for _ in 0..cut.imports {
        removed.note("CSS @import");
    }
    for _ in 0..cut.functions {
        removed.note("CSS function");
    }
}

fn clean_attributes(node: &NodeRef, tag: &str, removed: &mut Removed) {
    // name as written, lowercase name, value
    let attrs: Vec<(String, String, String)> = node
        .attrs()
        .iter()
        .map(|attr| {
            let written = match &attr.name.prefix {
                Some(prefix) => format!("{prefix}:{}", attr.name.local),
                None => attr.name.local.to_string(),
            };
            (written, attr.name.local.to_ascii_lowercase().to_string(), attr.value.to_string())
        })
        .collect();
    let mut kept: Vec<(String, String)> = Vec::new();
    for (written, name, value) in attrs {
        let value = without_controls(&value);
        let lower_written = written.to_ascii_lowercase();
        if name.starts_with("on") {
            removed.note(format!("{name} attribute"));
            continue;
        }
        let known = ATTRIBUTES.contains(&name.as_str()) || name.starts_with("data-") || name.starts_with("aria-");
        // `xlink:href` is read as `href`; other prefixed names (`xml:base`) aren't kept.
        let prefixed = lower_written != name && !(lower_written == "xlink:href" || lower_written.starts_with("xmlns"));
        if !known || prefixed {
            if !lower_written.starts_with("xmlns") {
                removed.note(format!("{lower_written} attribute"));
            }
            continue;
        }
        match name.as_str() {
            "href" | "src" => {
                let allowed = match (tag, name.as_str()) {
                    ("img" | "source" | "image", _) => Allowed::Asset,
                    _ => Allowed::Fragment,
                };
                if !local_ref(&value, allowed) {
                    removed.note(format!("outside address in {tag} {name}"));
                    continue;
                }
            },
            "srcset" => {
                let Some(rebuilt) = srcset(&value) else {
                    removed.note(format!("outside address in {tag} srcset"));
                    continue;
                };
                kept.push((written, rebuilt));
                continue;
            },
            // Only a page's own description: a refresh or a redirect is `http-equiv`, never kept.
            "content" if tag != "meta" => continue,
            // A name on an image or a form would stand in for the document's own properties
            // (`document.body`) for anything reading it.
            "name" if matches!(tag, "img" | "form") => {
                removed.note(format!("{tag} name"));
                continue;
            },
            // A layer's link is only ever a web address.
            super::edit::LINK_ATTR if !super::edit::link_ok(&value) => {
                removed.note(format!("{name} that isn't a web address"));
                continue;
            },
            _ => {},
        }
        let value = if CSS_VALUED.contains(&name.as_str()) {
            let (value, cut) = css::clean(&value);
            note_css(&cut, removed);
            value
        } else {
            value
        };
        kept.push((written, value));
    }
    node.remove_all_attrs();
    for (written, value) in kept {
        node.set_attr(&written, &value);
    }
}

/// A `srcset` (`a.png 1x, b.png 2x`) written again from its parts, or None unless every
/// candidate is a local asset with at most one `<number>x` or `<number>w` and nothing but
/// ASCII white space between them.
fn srcset(value: &str) -> Option<String> {
    let mut out = Vec::new();
    for candidate in value.split(',') {
        if candidate.chars().any(|ch| (ch.is_whitespace() || ch.is_control()) && !ch.is_ascii_whitespace()) {
            return None;
        }
        let parts: Vec<&str> = candidate.split_ascii_whitespace().collect();
        match parts.as_slice() {
            [] => continue,
            [url] if local_ref(url, Allowed::Asset) => out.push(url.to_string()),
            [url, descriptor] if local_ref(url, Allowed::Asset) && descriptor_ok(descriptor) => out.push(format!("{url} {descriptor}")),
            _ => return None,
        }
    }
    (!out.is_empty()).then(|| out.join(", "))
}

/// `2x`, `1.5x` or `640w`: a positive number, then `x` or `w` (`w` takes a whole number).
fn descriptor_ok(descriptor: &str) -> bool {
    let Some((number, unit)) = descriptor.split_at_checked(descriptor.len().saturating_sub(1)) else { return false };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let positive = number.bytes().any(|byte| matches!(byte, b'1'..=b'9'));
    match unit {
        "w" => digits(number) && positive,
        "x" => {
            let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
            (whole.is_empty() || digits(whole)) && digits(fraction) && !(whole.is_empty() && fraction.is_empty()) && positive
        },
        _ => false,
    }
}

/// Gives every layer an id: kept when well formed and the first to use it, else made from
/// the element's place (`l` and eight hex digits; `-2`, `-3`… when that is taken).
fn assign_ids(document: &Document) {
    let Some(body) = document.body() else { return };
    let mut taken: HashSet<String> = HashSet::new();
    let mut needs: Vec<NodeRef> = Vec::new();
    for node in body.descendants() {
        if !node.is_element() {
            continue;
        }
        let tag = tag_of(&node);
        let is_layer = !NOT_LAYERS.contains(&tag.as_str()) && !inside_svg(&node);
        match node.attr(LAYER_ATTR).map(|id| id.to_string()) {
            Some(id) if well_formed(&id) && !taken.contains(&id) => {
                taken.insert(id);
            },
            Some(_) if !is_layer => node.remove_attr(LAYER_ATTR),
            _ if is_layer => needs.push(node),
            _ => {},
        }
    }
    for node in needs {
        let base = format!("l{:08x}", place_hash(&node) as u32);
        let mut id = base.clone();
        let mut n = 2;
        while taken.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        node.set_attr(LAYER_ATTR, &id);
        taken.insert(id);
    }
}

/// Whether `node` is inside an `<svg>` (an icon's paths are one layer, the svg).
fn inside_svg(node: &NodeRef) -> bool {
    node.ancestors(None).iter().any(|up| tag_of(up) == "svg")
}

/// A hash of where `node` is: each step's tag and its place among its parent's elements.
fn place_hash(node: &NodeRef) -> u64 {
    let mut steps = Vec::new();
    let mut at = Some(*node);
    while let Some(here) = at {
        if !here.is_element() {
            break;
        }
        let index = here.parent().map_or(0, |parent| parent.element_children().iter().position(|child| child.id == here.id).unwrap_or(0));
        steps.push(format!("{}:{index}", tag_of(&here)));
        at = here.parent();
    }
    steps.reverse();
    // FNV-1a: stable across runs and builds, unlike the std hasher.
    steps.join("/").bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_tokens_are_named_from_the_root_sheet() {
        let html = "<html><head><style>/* palette */\n:root{--green-600:#2F7D6D;--ink:rgb(29, 27, 25);--paper:#fbf8f3ff;--fade:#00000080;--accent:var(--green-600);--color-brand_ink:#fff}\n.card{--not-root:#123456}\n@media (min-width:1px){:root{--wide:#abcdef}}</style></head><body><p>x</p></body></html>";
        let tokens = colour_tokens(html);
        let names: Vec<(&str, &str)> = tokens.iter().map(|token| (token.name.as_str(), token.hex.as_str())).collect();
        assert_eq!(names, [("Green 600", "#2f7d6d"), ("Ink", "#1d1b19"), ("Paper", "#fbf8f3"), ("Brand ink", "#ffffff")]);
    }

    #[test]
    fn a_colour_named_twice_keeps_its_first_name() {
        let tokens = colour_tokens("<style>html{--surface:#fff;--white:white} :root, .x {--Brand: rgb(47 125 109 / 100%)}</style>");
        assert_eq!(tokens, [ColourToken { name: "Surface".into(), hex: "#ffffff".into() }, ColourToken { name: "Brand".into(), hex: "#2f7d6d".into() }]);
        assert_eq!(token_name("--green-600"), "Green 600");
        assert_eq!(token_name("--colour-text-muted"), "Text muted");
        assert_eq!(token_name("--"), "");
    }

    #[test]
    fn colour_tokens_survive_cleaning() {
        let saved = clean("<style>:root{--green-600:#2f7d6d;--paper:#fbf8f3}</style><button style=\"background:var(--green-600)\">Book</button>").html;
        let names: Vec<String> = colour_tokens(&saved).into_iter().map(|token| token.name).collect();
        assert_eq!(names, ["Green 600", "Paper"]);
    }

    fn body(html: &str) -> String {
        let out = clean(html).html;
        let start = out.find("<body>").map_or(0, |at| at + "<body>".len());
        let end = out.rfind("</body>").unwrap_or(out.len());
        out[start..end].to_string()
    }

    const SCRIPTS: &str = r#"<div onclick="alert(1)" ONMOUSEOVER=alert(2) class="card">Hi<script>alert(3)</script></div>
<img src=x onerror=alert(4)><iframe src="https://e"></iframe><object data="x"></object><embed src="x">
<svg onload="alert(5)"><animate attributeName="href" to="javascript:alert(6)"/><foreignObject><div>x</div></foreignObject><set attributeName="onclick"/></svg>
<noscript><img src="assets/a.png"></noscript><template><script>alert(7)</script></template>
<base href="https://e/"><link rel="stylesheet" href="https://e/a.css"><meta http-equiv="refresh" content="0;url=https://e">"#;

    const ADDRESSES: &str = r##"<a href="javascript:alert(1)">a</a><a href=" JAVASCRIPT:alert(1)">b</a><a href="https://e">c</a><a href="#top">d</a>
<img src="https://e/x.png"><img src="//e/x.png"><img src="assets/ok.png"><img srcset="assets/a.png 1x, https://e/b.png 2x">
<svg><use href="https://e/s.svg#x"/><use xlink:href="data:image/svg+xml,x"/><use href="#icon"/><image href="assets/i.png"/></svg>
<form action="https://e/collect"><button formaction="https://e">Go</button></form>
<div style="background:url(https://e/t.png); color: red">x</div><rect fill="url(https://e/#g)"/>
<a href="java&#x09;script:alert(1)">e</a><a href="&#106;avascript:alert(1)">f</a><svg><a href="javascript:alert(1)"><text>g</text></a><a xlink:href="javascript:alert(1)"><text>h</text></a></svg>
<input type="image" src="https://e/i.png"><img src="assets/a.png" style="behavior:url(x.htc)"><p xml:base="https://e/">i</p>"##;

    const SHEETS: &[&str] = &[
        "<svg><style>a{content:\"&lt;/style&gt;&lt;img src=x onerror=alert(1)&gt;\"}</style></svg><style>b{content:\"\\3c/style>\"}</style>",
        "<style>\\<@import 'x';/style>\\<img src=x onerror=alert(1)></style>",
        "<svg><style>a{content:\"\\&lt;/style&gt;\\&lt;img src=x onerror=alert(1)&gt;\"}</style></svg>",
        "<svg><style>a{b:c}<a><text>u</text></a>rl(https://e/x)</style><style>d{e:f}<desc>x</desc></style></svg>",
        "<style>a{b:u@import;rl(https://e/x)}c{d:image-set(var(--x) 1x)}e{f:url(assets/a/*x*/.png)}</style>",
        "<head><meta charset=\"windows-1252\"><meta http-equiv=\"content-type\" content=\"text/html; charset=utf-7\"></head><p>+ADw-script+AD4-</p>",
        "<p title=\"a\x1b[31mb\">c\x1bd&#27;e\x0cf</p><style>a{b:c\x01d}</style>",
    ];

    #[test]
    fn strips_scripts_handlers_and_frames() {
        let nasty = SCRIPTS;
        let out = body(nasty);
        for gone in ["script", "alert", "onclick", "onmouseover", "onerror", "onload", "iframe", "object", "embed", "animate", "foreignobject", "<set", "noscript", "template", "<base", "<link", "http-equiv", "refresh"] {
            assert!(!out.to_ascii_lowercase().contains(gone), "{gone} kept in {out}");
        }
        assert!(out.contains(r#"<div class="card">Hi</div>"#), "{out}");
        let removed = clean(nasty).removed;
        assert!(removed.contains(&"script element".to_string()), "{removed:?}");
        assert!(removed.iter().any(|what| what.contains("onclick attribute")), "{removed:?}");
    }

    #[test]
    fn javascript_and_network_addresses_go() {
        let out = body(ADDRESSES);
        assert!(!out.contains("https://") && !out.contains("javascript") && !out.contains("//e"), "{out}");
        assert!(out.contains(r##"<a href="#top">d</a>"##), "{out}");
        assert!(out.contains(r#"<img src="assets/ok.png">"#), "{out}");
        assert!(out.contains(r##"<use href="#icon">"##), "{out}");
        assert!(out.contains(r#"<image href="assets/i.png">"#), "{out}");
        assert!(out.contains(r#"style="background:none; color: red""#), "{out}");
        assert!(!out.contains("action"), "{out}");
    }

    #[test]
    fn keeps_styles_and_layout() {
        let html = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>T</title><style>.a{color:#123;background:url(assets/bg.png)}</style></head><body><div class=\"a\" style=\"display:flex;gap:8px\" data-lf-id=\"hero\" aria-label=\"Hero\"><svg viewBox=\"0 0 10 10\"><defs><linearGradient id=\"g\"><stop offset=\"0\" stop-color=\"red\"/></linearGradient></defs><rect fill=\"url(#g)\" width=\"10\" height=\"10\"/></svg></div></body></html>";
        let out = clean(html).html;
        for kept in [".a{color:#123;background:url(assets/bg.png)}", "style=\"display:flex;gap:8px\"", "data-lf-id=\"hero\"", "aria-label=\"Hero\"", "viewBox=\"0 0 10 10\"", "fill=\"url(#g)\"", "<linearGradient id=\"g\">", "<meta charset=\"utf-8\">"] {
            assert!(out.contains(kept), "{kept} lost in {out}");
        }
        assert!(clean(html).removed.is_empty(), "{:?}", clean(html).removed);
    }

    #[test]
    fn a_style_sheet_cant_break_out() {
        // SVG's <style> holds text, so an escaped `</style>` in it is real text after parsing.
        let html = "<svg><style>a{content:\"&lt;/style&gt;&lt;img src=x onerror=alert(1)&gt;\"}</style></svg><style>b{content:\"\\3c/style>\"}</style>";
        let once = clean(html).html;
        let twice = clean(&once).html;
        assert_eq!(once, twice);
        assert!(!twice.contains("onerror=alert(1)>") && !Document::from(twice.as_str()).select("img").exists(), "{twice}");
    }

    #[test]
    fn an_escaped_tag_in_a_sheet_stays_text() {
        for html in [
            "<style>\\<@import 'x';/style>\\<img src=x onerror=alert(1)></style>",
            "<svg><style>a{content:\"\\&lt;/style&gt;\\&lt;img src=x onerror=alert(1)&gt;\"}</style></svg>",
        ] {
            let once = clean(html).html;
            assert!(!Document::from(once.as_str()).select("img").exists() && once.matches("</style").count() == 1, "{html} -> {once}");
            assert_eq!(clean(&once).html, once, "{html}");
        }
    }

    #[test]
    fn a_style_sheet_is_its_own_text_only() {
        let html = "<svg><style>a{b:c}<a><text>u</text></a>rl(https://e/x)</style><style>d{e:f}<desc>x</desc></style></svg>";
        let once = clean(html).html;
        assert!(once.contains("<style>a{b:c}rl(https://e/x)</style>") && !once.contains("<text>") && !once.contains("<desc>"), "{once}");
        assert_eq!(clean(&once).html, once);
        assert!(clean(html).removed.iter().any(|what| what.contains("element in a style sheet")));
    }

    #[test]
    fn a_srcset_is_written_again_from_checked_parts() {
        assert_eq!(srcset("assets/a.png 1x,\n assets/b.png   2x").as_deref(), Some("assets/a.png 1x, assets/b.png 2x"));
        assert_eq!(srcset("assets/a.png, assets/b.png 640w, assets/c.png .5x,").as_deref(), Some("assets/a.png, assets/b.png 640w, assets/c.png .5x"));
        for bad in [
            "assets/a.png 1x 2x",
            "assets/a.png 1y",
            "assets/a.png 0x",
            "assets/a.png 1.5w",
            "assets/a.png -1x",
            "assets/a.png 1e1x",
            "assets/a.png\u{a0}1x",
            "assets/a.png\u{2028}https://e/b.png",
            "assets/a.png\u{85}1x",
            "assets/a.png 1x, https://e/b.png 2x",
            "",
            ",",
        ] {
            assert_eq!(srcset(bad), None, "{bad:?}");
        }
        let out = body("<img srcset=\"assets/a.png   1x ,assets/b.png 2x\"><img srcset=\"assets/a.png 1x javascript:x\">");
        assert_eq!(out, r#"<img srcset="assets/a.png 1x, assets/b.png 2x"><img>"#);
    }

    #[test]
    fn the_document_is_utf_8_whatever_it_says() {
        let out = clean(SHEETS[5]).html;
        assert_eq!(out.matches("<meta").count(), 1, "{out}");
        assert!(out.starts_with(r#"<html><head><meta charset="utf-8">"#), "{out}");
        assert!(clean(SHEETS[5]).removed.contains(&"meta charset".to_string()));
        // One is written even when there was none, before a viewport.
        let out = clean(r#"<meta name="viewport" content="width=device-width"><p>x</p>"#).html;
        assert!(out.contains(r#"<head><meta charset="utf-8"><meta name="viewport" content="width=device-width"></head>"#), "{out}");
    }

    #[test]
    fn control_characters_go() {
        let out = clean(SHEETS[6]).html;
        assert!(!out.chars().any(|ch| ch.is_ascii_control() && !matches!(ch, '\t' | '\n' | '\r')), "{out:?}");
        assert!(out.contains(r#"<p title="a[31mb">cde f</p>"#) && out.contains("a{b:cd}"), "{out:?}");
    }

    #[test]
    fn unknown_harmless_elements_are_unwrapped() {
        assert_eq!(body("<font color=red><b>Bold</b> text</font><x-card>Card</x-card>"), "<b>Bold</b> textCard");
    }

    #[test]
    fn cleaning_twice_is_cleaning_once() {
        for html in [
            "<p>Plain</p>",
            "<div onclick=x style='background:url(https://e)'>a<script>b</script></div><svg><style>c{d:e}</style></svg>",
            "<table><tr><td>cell<div>block in a table</div></td></tr></table><p>unclosed <b>bold",
            "<select><option>One<option>Two</select><form><form>nested</form></form>",
            "<math><mi>x</mi></math><svg><desc><p>html in svg</p></desc></svg>",
            SCRIPTS,
            ADDRESSES,
        ]
        .into_iter()
        .chain(SHEETS.iter().copied())
        {
            let once = clean(html).html;
            assert_eq!(clean(&once).html, once, "{html}");
            let prepared = prepare(html).html;
            assert_eq!(prepare(&prepared).html, prepared, "{html}");
        }
    }

    #[test]
    fn layer_ids_are_given_kept_and_stable() {
        let html = "<div data-lf-id=\"hero\"><h1>Title</h1><p data-lf-id=\"bad id!\">Body</p><p data-lf-id=\"hero\">Again</p><br><svg><path d=\"M0 0\"/></svg></div>";
        let first = prepare(html).html;
        assert_eq!(prepare(html).html, first, "same document, same ids");
        let layers = layers(&first);
        let ids: Vec<&str> = layers.iter().map(|layer| layer.id.as_str()).collect();
        assert_eq!(ids.len(), 5, "{layers:?}");
        assert_eq!(ids[0], "hero");
        assert!(ids[1..].iter().all(|id| *id != "hero" && well_formed(id)), "{ids:?}");
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "unique: {ids:?}");
        assert!(!first.contains("<br data-lf-id") && !first.contains("<path data-lf-id"), "{first}");
        assert_eq!(layers[1].tag, "h1");
        assert_eq!(layers[1].text, "Title");
        assert_eq!(layers[1].parent.as_deref(), Some("hero"));
        assert_eq!(layers[0].parent, None);
        assert_eq!(layers[4].tag, "svg");

        // A bot adds an element: every id already there stays.
        let edited = first.replacen("<h1", "<p>New first</p><h1", 1);
        let again = super::layers(&prepare(&edited).html);
        for layer in &layers {
            assert!(again.iter().any(|other| other.id == layer.id && other.tag == layer.tag), "{} lost", layer.id);
        }
        assert_eq!(again.len(), 6);
    }

    #[test]
    fn snippets_are_short_and_folded() {
        let long = format!("<p>{}</p><img alt=\"A  photo\">", "word ".repeat(40));
        let layers = layers(&prepare(&long).html);
        assert_eq!(layers[0].text.chars().count(), SNIPPET);
        assert!(layers[0].text.ends_with('…'));
        assert_eq!(layers[1].text, "A photo");
    }

    #[test]
    fn layers_say_which_are_locked() {
        let html = prepare("<div data-lf-id=\"card\" data-lf-locked><p data-lf-id=\"line\">In it</p></div><p data-lf-id=\"free\">Free</p>").html;
        let layers = layers(&html);
        let marks: Vec<(&str, bool)> = layers.iter().map(|layer| (layer.id.as_str(), layer.locked)).collect();
        assert_eq!(marks, vec![("card", true), ("line", false), ("free", false)], "only its own mark: {html}");
    }
}
