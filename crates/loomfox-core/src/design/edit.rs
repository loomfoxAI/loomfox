//! Hand edits to one layer of a saved version: a few CSS properties on its inline style, its
//! link and whether it is locked. What may change is a closed list, each property with the
//! values it may take ([`allowed`]), so an edit can only ever write plain styling: no
//! addresses, no functions, nothing a browser would fetch or run. The edited document is
//! cleaned again and written whole, like any save, and the version keeps who drew it.

use std::path::Path;

use cssparser::{Parser, Token};
use dom_query::{Document, NodeRef};

use super::html::{self, LAYER_ATTR};
use super::{Version, VersionState};

/// The attribute that marks a layer locked: hand edits leave it and what is in it alone.
pub const LOCKED_ATTR: &str = "data-lf-locked";
/// The attribute that holds where a layer links to. Kept as data: a version never navigates,
/// and cleaning drops every network address in `href`.
pub const LINK_ATTR: &str = "data-lf-link";
/// The longest link.
const LINK_MAX: usize = 2000;

/// The shadows a layer may have, smallest first.
pub const SHADOWS: [&str; 3] = ["0 1px 3px rgba(0,0,0,0.12)", "0 4px 12px rgba(0,0,0,0.16)", "0 12px 32px rgba(0,0,0,0.22)"];
/// The fonts a layer may be set in.
pub const FONTS: [&str; 5] = [
    "Inter, sans-serif",
    "-apple-system, BlinkMacSystemFont, sans-serif",
    "\"Helvetica Neue\", Helvetica, Arial, sans-serif",
    "Georgia, serif",
    "\"Times New Roman\", Times, serif",
];

/// One hand edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// CSS properties to set on the layer's own style, each checked by [`allowed`]; an empty
    /// value takes the property off.
    Style(Vec<(String, String)>),
    /// Where the layer links to (an `http` or `https` address), or no link.
    Link(Option<String>),
    Locked(bool),
    /// A new layer drawn by hand, put last in the document (the layer named is the version's
    /// own top one, which must not be locked).
    Add(super::add::NewLayer),
}

impl Change {
    /// Whether every part of it is one a hand edit may make.
    pub fn valid(&self) -> bool {
        match self {
            Change::Style(set) => !set.is_empty() && set.len() <= 16 && set.iter().all(|(property, value)| value.is_empty() && known(property) || allowed(property, value)),
            Change::Link(Some(link)) => link_ok(link),
            Change::Link(None) | Change::Locked(_) => true,
            Change::Add(layer) => layer.valid(),
        }
    }
}

/// Whether `link` may be a layer's link: an `http` or `https` address.
pub fn link_ok(link: &str) -> bool {
    link.len() <= LINK_MAX
        && !link.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        && url::Url::parse(link).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
}

/// The properties a hand edit may set.
const PROPERTIES: &[&str] = &[
    "width", "height", "min-width", "max-width", "min-height", "max-height", "flex-grow", "position", "display", "flex-direction",
    "flex-wrap", "justify-content", "align-items", "align-self", "gap", "padding-top", "padding-right", "padding-bottom",
    "padding-left", "margin-top", "margin-right", "margin-bottom", "margin-left", "background-color", "opacity",
    "border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius",
    "border-style", "border-width", "box-shadow", "font-family", "font-weight", "font-size", "line-height", "letter-spacing",
    "text-align", "color", "font-style", "text-decoration-line",
];

fn known(property: &str) -> bool {
    PROPERTIES.contains(&property)
}

/// `text` as a plain decimal number (at most 5 digits before the point and 3 after), within
/// `lo..=hi`.
fn number(text: &str, lo: f64, hi: f64) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = !whole.is_empty()
        && whole.len() <= 5
        && whole.bytes().all(|b| b.is_ascii_digit())
        && part.len() <= 3
        && part.bytes().all(|b| b.is_ascii_digit())
        && (part.is_empty() == !digits.contains('.'));
    plain && text.parse::<f64>().is_ok_and(|n| n.is_finite() && (lo..=hi).contains(&n))
}

fn unit(value: &str, unit: &str, lo: f64, hi: f64) -> bool {
    value.strip_suffix(unit).is_some_and(|n| number(n, lo, hi))
}

fn px(value: &str, lo: f64, hi: f64) -> bool {
    unit(value, "px", lo, hi) || (value == "0" && lo <= 0.0)
}

fn hex(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether a hand edit may set `property` to `value`.
pub fn allowed(property: &str, value: &str) -> bool {
    let one_of = |choices: &[&str]| choices.contains(&value);
    match property {
        "width" | "height" => px(value, 1.0, 10_000.0) || one_of(&["100%", "auto", "fit-content"]),
        "min-width" | "min-height" => px(value, 0.0, 10_000.0) || value == "auto",
        "max-width" | "max-height" => px(value, 1.0, 10_000.0) || value == "none",
        "flex-grow" => number(value, 0.0, 99.0),
        "position" => one_of(&["static", "relative", "absolute"]),
        "display" => one_of(&["block", "flex", "grid"]),
        "flex-direction" => one_of(&["row", "column"]),
        "flex-wrap" => one_of(&["wrap", "nowrap"]),
        "justify-content" => one_of(&["normal", "flex-start", "center", "flex-end", "space-between"]),
        "align-items" => one_of(&["normal", "flex-start", "center", "flex-end", "stretch"]),
        "align-self" => one_of(&["auto", "flex-start", "center", "flex-end", "stretch"]),
        "gap" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => px(value, 0.0, 2000.0),
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => px(value, -2000.0, 2000.0) || value == "auto",
        "background-color" => hex(value) || value == "transparent",
        "color" => hex(value),
        "opacity" => number(value, 0.0, 1.0),
        "border-top-left-radius" | "border-top-right-radius" | "border-bottom-right-radius" | "border-bottom-left-radius" => px(value, 0.0, 2000.0),
        "border-style" => one_of(&["none", "solid", "dashed"]),
        "border-width" => px(value, 0.0, 100.0),
        "box-shadow" => value == "none" || SHADOWS.contains(&value),
        "font-family" => FONTS.contains(&value),
        "font-weight" => one_of(&["100", "200", "300", "400", "500", "600", "700", "800", "900"]),
        "font-size" => px(value, 1.0, 400.0),
        "line-height" => px(value, 1.0, 1000.0) || value == "normal",
        "letter-spacing" => unit(value, "em", -1.0, 2.0) || value == "0",
        "text-align" => one_of(&["left", "center", "right", "justify"]),
        "font-style" => one_of(&["normal", "italic"]),
        "text-decoration-line" => one_of(&["none", "underline", "line-through"]),
        _ => false,
    }
}

/// `style` (a `style` attribute's text) with each of `set` put last, in place of any
/// declaration of the same property; an empty value only takes it off. Declarations are split
/// where CSS splits them, so a `;` inside a string or a function stays where it is.
pub fn restyle(style: &str, set: &[(String, String)]) -> String {
    let mut parser = Parser::new(style);
    let mut cuts = Vec::new();
    loop {
        match parser.next_including_whitespace_and_comments() {
            // Taken after the token: before it, a block skipped on the way (`rgb(…)`) would put
            // the cut inside that block.
            Ok(Token::Semicolon) => cuts.push(parser.position().byte_index() - 1),
            Ok(_) => {},
            Err(_) => break,
        }
    }
    let mut kept = Vec::new();
    let mut start = 0;
    for end in cuts.into_iter().chain(std::iter::once(style.len())) {
        let part = style.get(start..end).map(str::trim).unwrap_or_default();
        start = (end + 1).min(style.len());
        if part.is_empty() {
            continue;
        }
        let name = part.split_once(':').map(|(name, _)| name.trim().to_ascii_lowercase()).unwrap_or_default();
        if !set.iter().any(|(property, _)| *property == name) {
            kept.push(part.to_string());
        }
    }
    kept.extend(set.iter().filter(|(_, value)| !value.is_empty()).map(|(property, value)| format!("{property}: {value}")));
    kept.join("; ")
}

/// The layer `id` in `document`, found by comparing ids (never by a selector built from one).
fn find<'a>(document: &'a Document, id: &str) -> Option<NodeRef<'a>> {
    document.root().descendants().into_iter().find(|node| node.is_element() && node.attr(LAYER_ATTR).is_some_and(|attr| &*attr == id))
}

/// Whether `node` or a layer it is in is locked.
fn locked(node: &NodeRef) -> bool {
    node.has_attr(LOCKED_ATTR) || node.ancestors(None).into_iter().any(|up| up.has_attr(LOCKED_ATTR))
}

/// `html` (a saved version) with `change` made to layer `layer`, cleaned again; why not when
/// it can't be made.
pub fn apply(html: &str, layer: &str, change: &Change) -> Result<String, String> {
    if !change.valid() {
        return Err("That change can't be made by hand.".into());
    }
    let document = Document::from(html::clean(html).html.as_str());
    let node = find(&document, layer).ok_or("That layer isn't in this version any more.")?;
    if locked(&node) && *change != Change::Locked(false) {
        return Err("That layer is locked. Unlock it to change it.".into());
    }
    match change {
        Change::Style(set) => {
            let style = restyle(&node.attr("style").unwrap_or_default(), set);
            if style.is_empty() {
                node.remove_attr("style");
            } else {
                node.set_attr("style", &style);
            }
        },
        Change::Link(Some(link)) => node.set_attr(LINK_ATTR, link),
        Change::Link(None) => node.remove_attr(LINK_ATTR),
        Change::Locked(true) => node.set_attr(LOCKED_ATTR, ""),
        Change::Locked(false) => node.remove_attr(LOCKED_ATTR),
        Change::Add(layer) => super::add::insert(&document, layer)?,
    }
    Ok(html::prepare(&document.html()).html)
}

/// Makes `change` to layer `layer` of version `version` on page `page` of design `design` and
/// writes it, keeping who drew it, its title and when. A picked version, one still being
/// drawn or one that failed is left as it is.
pub fn edit_layer(company: &Path, design: &str, page: &str, version: &str, layer: &str, change: &Change) -> Result<Version, String> {
    let whole = super::open(company, design).ok_or_else(|| format!("No design {design}."))?;
    let found = whole.page(page).ok_or_else(|| format!("No page {page} in {design}."))?;
    let shown = found.version(version).ok_or_else(|| format!("No version {version} on page {page}."))?;
    match shown.state {
        VersionState::Ready => {},
        VersionState::Drawing => return Err(format!("{} is still being drawn.", shown.label)),
        VersionState::Failed => return Err(format!("{} has nothing to change.", shown.label)),
    }
    if super::records::try_read(company, &whole)?.picked_for(&found.id).is_some_and(|pick| pick.version == shown.id) {
        return Err(format!("{} is picked, so it stays as it was when picked. Ask for a new version to change it.", shown.label));
    }
    let dir = super::version_dir(&found.path, &shown.id)?;
    let text = super::read_document(&dir.join("index.html")).ok_or_else(|| format!("{} has no document yet.", shown.label))?;
    let out = apply(&text, layer, change)?;
    // Marked edited by you first, as the version will be; the document is written only once the
    // mark is saved, and the mark is taken back if the document can't be.
    let digest = super::content_digest_of(&super::html::clean(&out).html, &shown.assets_dir())
        .ok_or_else(|| format!("{} can't be changed by hand: its assets folder holds more than a saved version may, or something a save doesn't make.", shown.label))?;
    super::records::hand_edit(company, &whole, &found.id, &shown.id, digest, || {
        #[cfg(test)]
        BEFORE_WRITE.with(|hook| hook.borrow().as_ref().map(|hook| hook()));
        // The folder is checked again right before the write, from the company folder down.
        let dir = super::checked_version_dir(company, &whole.id, &found.id, &shown.id)?;
        crate::write_atomic(&dir.join("index.html"), out.as_bytes()).map_err(|error| format!("Couldn't write the version: {error}"))
    })?;
    Ok(shown.clone())
}

#[cfg(test)]
thread_local! {
    /// Run by a hand edit right before it writes the document: for tests.
    static BEFORE_WRITE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r##"<!DOCTYPE html><html><head></head><body><div data-lf-id="root" style="display:flex; background:url(data:image/png;base64,AA==); gap:4px"><a data-lf-id="cta" href="#top" style="color:#fff">Book</a><p data-lf-id="note">Hi</p></div></body></html>"##;

    fn style_of(html: &str, id: &str) -> String {
        let document = Document::from(html);
        find(&document, id).and_then(|node| node.attr("style")).map(|style| style.to_string()).unwrap_or_default()
    }

    /// A declaration holding a function (a colour, a shadow) is cut whole, whatever its
    /// characters, and edits after it keep it as it was.
    #[test]
    fn restyle_keeps_functions_whole() {
        let set = |property: &str, value: &str| vec![(property.to_string(), value.to_string())];
        assert_eq!(restyle("color:rgb(가,0,0); gap:1px", &set("gap", "8px")), "color:rgb(가,0,0); gap: 8px");
        let shadowed = restyle(&restyle("opacity:1", &set("box-shadow", SHADOWS[1])), &set("gap", "8px"));
        let again = restyle(&shadowed, &set("opacity", "0.5"));
        assert_eq!(again, format!("box-shadow: {}; gap: 8px; opacity: 0.5", SHADOWS[1]));
    }

    /// A link a bot wrote that isn't a web address, and a name that would stand in for the
    /// document's own properties, are cleaned away.
    #[test]
    fn cleaning_drops_bad_links_and_clobbering_names() {
        let cleaned = super::super::html::clean(r#"<a data-lf-link="javascript:alert(1)">x</a><b data-lf-link="https://example.com">y</b><img name="defaultView" src="assets/a.png"><form name="body"></form><input name="email">"#).html;
        assert!(!cleaned.contains("javascript") && cleaned.contains("https://example.com"), "{cleaned}");
        assert!(!cleaned.contains("defaultView") && !cleaned.contains("name=\"body\"") && cleaned.contains("name=\"email\""), "{cleaned}");
    }

    #[test]
    fn only_listed_properties_and_plain_values_pass() {
        for (property, value) in [
            ("width", "330px"), ("width", "100%"), ("height", "fit-content"), ("max-width", "none"), ("gap", "8px"), ("padding-left", "0"),
            ("margin-top", "-4px"), ("margin-left", "auto"), ("background-color", "#2f7d6d"), ("background-color", "transparent"),
            ("opacity", "0.5"), ("font-weight", "600"), ("line-height", "16px"), ("letter-spacing", "0.02em"), ("box-shadow", SHADOWS[1]),
            ("font-family", FONTS[3]), ("display", "flex"), ("flex-grow", "1"), ("border-style", "dashed"),
        ] {
            assert!(allowed(property, value), "{property}: {value}");
        }
        for (property, value) in [
            ("background", "#fff"), ("background-image", "url(x)"), ("width", "calc(1px)"), ("width", "1e3px"), ("width", "NaNpx"),
            ("width", "0px"), ("color", "red"), ("color", "#fff"), ("color", "#ffffff;x:y"), ("opacity", "2"), ("font-family", "x"),
            ("box-shadow", "0 0 1px url(x)"), ("display", "none"), ("gap", "-1px"), ("font-size", "12"), ("width", "12.3456px"),
            ("content", "'x'"), ("behavior", "url(x.htc)"), ("width", "1.px"), ("width", ".5px"),
        ] {
            assert!(!allowed(property, value), "{property}: {value}");
        }
        assert!(Change::Style(vec![("gap".into(), String::new())]).valid(), "an empty value takes a listed property off");
        assert!(!Change::Style(vec![("background".into(), String::new())]).valid());
        assert!(!Change::Style(Vec::new()).valid());
    }

    #[test]
    fn links_are_web_addresses_only() {
        assert!(link_ok("https://example.com/book?x=1"));
        assert!(link_ok("http://example.com"));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "https://", "example.com", "https://a b.com", "mailto:a@b.c"] {
            assert!(!link_ok(bad), "{bad}");
        }
    }

    #[test]
    fn restyling_replaces_and_keeps_what_it_should() {
        let out = restyle("display:flex; background:url(data:image/png;base64,AA==); gap:4px", &[("gap".into(), "8px".into()), ("color".into(), "#000000".into())]);
        assert_eq!(out, "display:flex; background:url(data:image/png;base64,AA==); gap: 8px; color: #000000");
        assert_eq!(restyle("gap: 8px; color: red", &[("gap".into(), String::new())]), "color: red");
        assert_eq!(restyle("", &[("gap".into(), "2px".into())]), "gap: 2px");
        assert_eq!(restyle("content:'a;b'; gap:1px", &[("gap".into(), "2px".into())]), "content:'a;b'; gap: 2px");
    }

    #[test]
    fn an_edit_changes_only_its_layer_and_survives_cleaning() {
        let out = apply(DOC, "cta", &Change::Style(vec![("background-color".into(), "#2f7d6d".into()), ("font-weight".into(), "700".into())])).unwrap();
        assert_eq!(style_of(&out, "cta"), "color:#fff; background-color: #2f7d6d; font-weight: 700");
        assert_eq!(style_of(&out, "root"), style_of(&html::clean(DOC).html, "root"));
        assert_eq!(html::clean(&out).html, out, "already clean");
        assert_eq!(html::layers(&out).iter().map(|layer| layer.id.as_str()).collect::<Vec<_>>(), ["root", "cta", "note"], "ids kept");
        let linked = apply(&out, "cta", &Change::Link(Some("https://example.com/book".into()))).unwrap();
        assert!(html::clean(&linked).html.contains(r#"data-lf-link="https://example.com/book""#), "{linked}");
        assert!(linked.contains(r##"href="#top""##));
        let unlinked = apply(&linked, "cta", &Change::Link(None)).unwrap();
        assert!(!unlinked.contains(LINK_ATTR));
    }

    #[test]
    fn locked_layers_and_their_insides_stay_put() {
        let locked = apply(DOC, "root", &Change::Locked(true)).unwrap();
        assert!(html::clean(&locked).html.contains(LOCKED_ATTR));
        let gap = Change::Style(vec![("gap".into(), "1px".into())]);
        assert!(apply(&locked, "root", &gap).is_err());
        assert!(apply(&locked, "cta", &gap).is_err(), "a layer in a locked one is locked too");
        let open = apply(&locked, "root", &Change::Locked(false)).unwrap();
        assert!(apply(&open, "cta", &gap).is_ok());
    }

    #[test]
    fn an_edit_keeps_who_drew_it_and_never_touches_a_pick() {
        use crate::design::{Author, Draft, NewDesign, Target, VersionState, create, open, records, save_version, set_state};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        let draft = |target| Draft { target, html: DOC, assets: None, title: Some("Calmer".into()), author: Author::Bot("fern".into()) };
        save_version(&company, "x", "page-1", draft(Target::Next)).unwrap();
        save_version(&company, "x", "page-1", draft(Target::Next)).unwrap();
        let gap = Change::Style(vec![("gap".into(), "12px".into())]);
        edit_layer(&company, "x", "page-1", "a", "root", &gap).unwrap();
        let a = open(&company, "x").unwrap().pages[0].version("a").unwrap().clone();
        assert_eq!((a.author.clone(), a.title.as_deref(), a.state), (Author::Bot("fern".into()), Some("Calmer"), VersionState::Ready));
        assert!(style_of(&crate::design::read_html(&a).unwrap(), "root").ends_with("gap: 12px"));
        let design = open(&company, "x").unwrap();
        let kept = records::read(&company, &design);
        assert!(kept.edited_by_you(&design, "page-1", "a") && !kept.edited_by_you(&design, "page-1", "b"), "marked edited by you");
        records::pick(&company, &design, "page-1", "a", Author::Person(crate::fox::GOD.into()), None).unwrap();
        let before = std::fs::read(a.html_path()).unwrap();
        assert!(edit_layer(&company, "x", "page-1", "a", "root", &gap).unwrap_err().contains("picked"));
        assert_eq!(std::fs::read(a.html_path()).unwrap(), before);
        set_state(&company, "x", "page-1", "b", VersionState::Drawing, None).unwrap();
        assert!(edit_layer(&company, "x", "page-1", "b", "root", &gap).unwrap_err().contains("being drawn"));
        assert!(edit_layer(&company, "x", "page-1", "z", "root", &gap).is_err());
    }

    /// "Edited by you" holds only while the version is as your hand edit left it: anything that
    /// rewrites its file afterwards (a bot saving over it) takes the mark away.
    #[test]
    fn edited_by_you_ends_once_the_file_changes() {
        use crate::design::{Author, Draft, NewDesign, Target, create, open, records, save_version};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        let draft = |target, html| Draft { target, html, assets: None, title: None, author: Author::Bot("fern".into()) };
        save_version(&company, "x", "page-1", draft(Target::Next, DOC)).unwrap();
        let gap = Change::Style(vec![("gap".into(), "12px".into())]);
        edit_layer(&company, "x", "page-1", "a", "root", &gap).unwrap();
        let marked = |company: &std::path::Path| {
            let design = open(company, "x").unwrap();
            records::read(company, &design).edited_by_you(&design, "page-1", "a")
        };
        assert!(marked(&company));
        // Fern saves over A: the content isn't yours any more.
        save_version(&company, "x", "page-1", draft(Target::Existing("a".into()), &DOC.replace("Book", "Reserve"))).unwrap();
        assert!(!marked(&company), "a bot's rewrite isn't edited by you");
        // Written straight to the file, too.
        edit_layer(&company, "x", "page-1", "a", "root", &gap).unwrap();
        assert!(marked(&company));
        let a = open(&company, "x").unwrap().pages[0].version("a").unwrap().clone();
        std::fs::write(a.html_path(), DOC).unwrap();
        assert!(!marked(&company), "a file written by anything else isn't edited by you");
    }

    /// The mark and the document change together: when the mark can't be saved the document is
    /// left alone, and when the document can't be written the mark is taken back.
    #[cfg(unix)]
    #[test]
    fn a_hand_edit_is_marked_with_its_document_or_not_at_all() {
        use std::os::unix::fs::PermissionsExt;
        use crate::design::{Author, Draft, NewDesign, Target, create, open, records, save_version};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        save_version(&company, "x", "page-1", Draft { target: Target::Next, html: DOC, assets: None, title: None, author: Author::Bot("fern".into()) }).unwrap();
        let design = open(&company, "x").unwrap();
        let a = design.pages[0].version("a").unwrap().clone();
        let gap = Change::Style(vec![("gap".into(), "12px".into())]);
        let lock = |path: &std::path::Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();

        // The records can't be written: the document stays as it was.
        let kept = records::file(&company, &design).unwrap();
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        let before = std::fs::read(a.html_path()).unwrap();
        lock(kept.parent().unwrap(), 0o555);
        let refused = edit_layer(&company, "x", "page-1", "a", "root", &gap);
        lock(kept.parent().unwrap(), 0o755);
        assert!(refused.is_err());
        assert_eq!(std::fs::read(a.html_path()).unwrap(), before, "no document change without its mark");
        assert!(!records::read(&company, &design).edited_by_you(&design, "page-1", "a"));

        // The document can't be written: the new mark is taken back, and the last edit's stays.
        edit_layer(&company, "x", "page-1", "a", "root", &Change::Style(vec![("gap".into(), "8px".into())])).unwrap();
        let (records_before, before) = (std::fs::read(&kept).unwrap(), std::fs::read(a.html_path()).unwrap());
        let folder = a.html_path().parent().unwrap().to_path_buf();
        lock(&folder, 0o555);
        let failed = edit_layer(&company, "x", "page-1", "a", "root", &gap);
        lock(&folder, 0o755);
        assert!(failed.unwrap_err().contains("Couldn't write the version"));
        assert_eq!(std::fs::read(a.html_path()).unwrap(), before);
        assert_eq!(std::fs::read(&kept).unwrap(), records_before, "the records are as they were");
        assert!(records::read(&company, &design).edited_by_you(&design, "page-1", "a"), "still as your last edit left it");
    }

    /// A folder on the way to the version (the design's, its page's or the version's own)
    /// swapped for a link after the edit began is refused at the write, even when the link
    /// leads to that same folder: nothing is written, and no mark is kept.
    #[cfg(unix)]
    #[test]
    fn a_hand_edit_checks_its_folders_again_right_before_writing() {
        use crate::design::{Author, Draft, NewDesign, Target, create, open, records, save_version};
        for level in ["design", "page", "version"] {
            let dir = tempfile::tempdir().unwrap();
            let company = dir.path().join("co");
            std::fs::create_dir_all(company.join("projects/booking")).unwrap();
            std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
            create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
            save_version(&company, "x", "page-1", Draft { target: Target::Next, html: DOC, assets: None, title: None, author: Author::Bot("fern".into()) }).unwrap();
            let design = open(&company, "x").unwrap();
            let version = design.pages[0].version("a").unwrap().path.clone();
            let folder = match level {
                "design" => company.join("designs/x"),
                "page" => design.pages[0].path.clone(),
                _ => version.clone(),
            };
            let moved = folder.with_file_name("moved");
            let html = moved.join(version.strip_prefix(&folder).unwrap()).join("index.html");
            let (from, to) = (folder.clone(), moved.clone());
            super::BEFORE_WRITE.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    std::fs::rename(&from, &to).unwrap();
                    std::os::unix::fs::symlink(&to, &from).unwrap();
                }))
            });
            let gap = Change::Style(vec![("gap".into(), "12px".into())]);
            let refused = edit_layer(&company, "x", "page-1", "a", "root", &gap);
            super::BEFORE_WRITE.with(|hook| *hook.borrow_mut() = None);
            assert!(refused.as_ref().unwrap_err().contains("isn't a plain folder"), "{level}: {refused:?}");
            assert!(!std::fs::read_to_string(&html).unwrap().contains("gap: 12px"), "{level}: nothing written through the link");
            assert!(records::read(&company, &design).hand_edits.is_empty(), "{level}: no mark kept");
        }
    }

    /// An asset that is a link, or anything but a plain file, is never read for the digest:
    /// the version can't be changed by hand.
    #[cfg(unix)]
    #[test]
    fn a_digest_never_reads_through_a_link_or_a_pipe() {
        use crate::design::{Author, Draft, NewDesign, Target, create, open, save_version};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        save_version(&company, "x", "page-1", Draft { target: Target::Next, html: DOC, assets: None, title: None, author: Author::Bot("fern".into()) }).unwrap();
        let a = open(&company, "x").unwrap().pages[0].version("a").unwrap().clone();
        std::fs::create_dir_all(a.assets_dir()).unwrap();
        let big = dir.path().join("big.bin");
        std::fs::File::create(&big).unwrap().set_len(super::super::ASSETS_MAX + 1).unwrap();
        std::os::unix::fs::symlink(&big, a.assets_dir().join("big.png")).unwrap();
        assert_eq!(crate::design::content_digest(&a), None);
        let gap = Change::Style(vec![("gap".into(), "12px".into())]);
        assert!(edit_layer(&company, "x", "page-1", "a", "root", &gap).unwrap_err().contains("can't be changed by hand"));
        // Opened by name, a link isn't followed and a pipe isn't waited on.
        let mut hash = <sha2::Sha256 as sha2::Digest>::new();
        assert_eq!(super::super::hash_asset(&mut hash, &a.assets_dir().join("big.png"), u64::MAX), None);
        let pipe = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        assert_eq!(super::super::hash_asset(&mut hash, &pipe, u64::MAX), None);
        // A plain file is read, within its budget only.
        let small = dir.path().join("small.png");
        std::fs::write(&small, b"12345").unwrap();
        assert_eq!(super::super::hash_asset(&mut hash, &small, 10), Some(5));
        assert_eq!(super::super::hash_asset(&mut hash, &small, 4), None);
    }

    /// A version whose assets folder holds more files than a save copies can't be changed by
    /// hand, and its document stays as it was.
    #[test]
    fn a_hand_edit_is_refused_over_the_assets_limit() {
        use crate::design::{Author, Draft, NewDesign, Target, create, open, records, save_version};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        save_version(&company, "x", "page-1", Draft { target: Target::Next, html: DOC, assets: None, title: None, author: Author::Bot("fern".into()) }).unwrap();
        let design = open(&company, "x").unwrap();
        let a = design.pages[0].version("a").unwrap().clone();
        std::fs::create_dir_all(a.assets_dir()).unwrap();
        for n in 0..=super::super::ASSET_FILES_MAX {
            std::fs::write(a.assets_dir().join(format!("f{n}.png")), b"x").unwrap();
        }
        assert_eq!(crate::design::content_digest(&a), None);
        let before = std::fs::read(a.html_path()).unwrap();
        let gap = Change::Style(vec![("gap".into(), "12px".into())]);
        assert!(edit_layer(&company, "x", "page-1", "a", "root", &gap).unwrap_err().contains("can't be changed by hand"));
        assert_eq!(std::fs::read(a.html_path()).unwrap(), before);
        assert!(records::read(&company, &design).hand_edits.is_empty());
        // Within the limit it can.
        std::fs::remove_file(a.assets_dir().join("f0.png")).unwrap();
        assert!(edit_layer(&company, "x", "page-1", "a", "root", &gap).is_ok());
    }

    #[test]
    fn refused_changes_write_nothing() {
        assert!(apply(DOC, "gone", &Change::Locked(true)).is_err());
        assert!(apply(DOC, "cta", &Change::Style(vec![("background".into(), "url(https://e/x.png)".into())])).is_err());
        assert!(apply(DOC, "cta", &Change::Link(Some("javascript:alert(1)".into()))).is_err());
    }
}
