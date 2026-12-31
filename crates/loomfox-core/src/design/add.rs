//! New layers drawn by hand on the canvas: a frame dragged out, a line of text placed, a path
//! drawn with the pen. The editor sends only numbers, the text and the id it gave the layer;
//! the markup is written here, from those alone, so a drawn layer can only ever be one of these
//! three shapes. It goes last in the document's body, placed where it was drawn, and the whole
//! document is cleaned again on the way to disk like any save.

use dom_query::Document;

use super::html::{LAYER_ATTR, well_formed};

/// The longest text a placed text layer may hold.
pub const TEXT_MAX: usize = 2000;
/// The most points a drawn path may have.
pub const POINTS_MAX: usize = 400;
/// How far from the document's corner a layer may be placed, in CSS pixels.
const PLACE_MIN: f64 = -2000.0;
const PLACE_MAX: f64 = 50_000.0;
/// The largest a drawn frame may be.
const SIZE_MAX: f64 = 10_000.0;
/// The pen's line: its width, and the room kept around it so round ends aren't clipped.
const STROKE: f64 = 2.0;

/// A layer drawn by hand.
#[derive(Clone, Debug, PartialEq)]
pub struct NewLayer {
    /// The id the editor gave it: well formed, and not used in the version yet.
    pub id: String,
    pub shape: Shape,
}

/// What was drawn, in the document's own pixels (its top left corner is 0, 0).
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// A frame dragged from (`x`, `y`).
    Frame { x: f64, y: f64, width: f64, height: f64 },
    /// Text placed at (`x`, `y`). Line breaks are kept.
    Text { x: f64, y: f64, text: String },
    /// A line through `points`, in order.
    Path { points: Vec<(f64, f64)> },
}

// Floats are compared as they came: a NaN never passes `valid` anyway.
impl Eq for NewLayer {}

fn place_ok(n: f64) -> bool {
    n.is_finite() && (PLACE_MIN..=PLACE_MAX).contains(&n)
}

fn size_ok(n: f64) -> bool {
    n.is_finite() && (1.0..=SIZE_MAX).contains(&n)
}

impl NewLayer {
    /// Whether it is one a hand may draw: a well formed id, places and sizes in range, text
    /// that isn't blank or too long, a path of 2 to [`POINTS_MAX`] points.
    pub fn valid(&self) -> bool {
        well_formed(&self.id)
            && match &self.shape {
                Shape::Frame { x, y, width, height } => place_ok(*x) && place_ok(*y) && size_ok(*width) && size_ok(*height),
                Shape::Text { x, y, text } => {
                    place_ok(*x) && place_ok(*y) && !text.trim().is_empty() && text.chars().count() <= TEXT_MAX && !text.chars().any(|ch| ch.is_control() && ch != '\n')
                },
                Shape::Path { points } => {
                    (2..=POINTS_MAX).contains(&points.len())
                        && points.iter().all(|(x, y)| place_ok(*x) && place_ok(*y))
                        && bounds(points).is_some_and(|(left, top, right, bottom)| right - left <= SIZE_MAX && bottom - top <= SIZE_MAX)
                },
            }
    }

    /// The layer's markup. Every value in it is a number written here, a fixed word, or the
    /// text escaped.
    pub fn markup(&self) -> String {
        let id = &self.id;
        match &self.shape {
            Shape::Frame { x, y, width, height } => format!(
                "<div {LAYER_ATTR}=\"{id}\" style=\"position: absolute; left: {}px; top: {}px; width: {}px; height: {}px; box-sizing: border-box; \
                 background-color: #ffffff; border-style: solid; border-width: 1px; border-color: #d9d2c7\"></div>",
                num(*x),
                num(*y),
                num(*width),
                num(*height),
            ),
            Shape::Text { x, y, text } => format!(
                "<p {LAYER_ATTR}=\"{id}\" style=\"position: absolute; left: {}px; top: {}px; margin: 0; font-family: Inter, sans-serif; \
                 font-size: 16px; line-height: 22px; color: #1d1b19; white-space: pre\">{}</p>",
                num(*x),
                num(*y),
                escape(text),
            ),
            Shape::Path { points } => {
                let (left, top, right, bottom) = bounds(points).unwrap_or_default();
                let (left, top) = (left - STROKE, top - STROKE);
                let (width, height) = ((right + STROKE - left).max(1.0), (bottom + STROKE - top).max(1.0));
                let mut d = String::new();
                for (n, (x, y)) in points.iter().enumerate() {
                    d.push_str(if n == 0 { "M" } else { " L" });
                    d.push_str(&format!("{} {}", num(x - left), num(y - top)));
                }
                format!(
                    "<svg {LAYER_ATTR}=\"{id}\" style=\"position: absolute; left: {}px; top: {}px; width: {}px; height: {}px; overflow: visible\" \
                     width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" fill=\"none\"><path d=\"{d}\" fill=\"none\" stroke=\"#1d1b19\" stroke-width=\"{}\" \
                     stroke-linecap=\"round\" stroke-linejoin=\"round\"></path></svg>",
                    num(left),
                    num(top),
                    num(width),
                    num(height),
                    num(width),
                    num(height),
                    num(width),
                    num(height),
                    num(STROKE),
                )
            },
        }
    }
}

/// The box around `points`: left, top, right, bottom.
fn bounds(points: &[(f64, f64)]) -> Option<(f64, f64, f64, f64)> {
    let (first, rest) = points.split_first()?;
    Some(rest.iter().fold((first.0, first.1, first.0, first.1), |(l, t, r, b), (x, y)| (l.min(*x), t.min(*y), r.max(*x), b.max(*y))))
}

/// `n` to a tenth, without a trailing `.0`.
fn num(n: f64) -> String {
    let tenth = (n * 10.0).round() / 10.0;
    let tenth = if tenth == 0.0 { 0.0 } else { tenth };
    if tenth.fract() == 0.0 { format!("{tenth:.0}") } else { format!("{tenth:.1}") }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Puts `layer` last in `document`'s body; why not when its id is taken or there is no body.
pub(super) fn insert(document: &Document, layer: &NewLayer) -> Result<(), String> {
    let taken = document.root().descendants().into_iter().any(|node| node.is_element() && node.attr(LAYER_ATTR).is_some_and(|attr| *attr == *layer.id));
    if taken {
        return Err("That layer is already in this version.".into());
    }
    let body = document.body().ok_or("This version has no page to draw on.")?;
    body.append_html(layer.markup());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::edit::{Change, apply};
    use super::super::html;
    use super::*;

    const DOC: &str = r#"<!DOCTYPE html><html><head></head><body><div data-lf-id="root" style="padding:20px"><p data-lf-id="note">Hi</p></div></body></html>"#;

    fn frame() -> NewLayer {
        NewLayer { id: "n1a2b3c4d".into(), shape: Shape::Frame { x: 24.0, y: 40.5, width: 120.0, height: 80.0 } }
    }

    fn text(text: &str) -> NewLayer {
        NewLayer { id: "n5e6f7a8b".into(), shape: Shape::Text { x: 30.0, y: 60.0, text: text.into() } }
    }

    fn path() -> NewLayer {
        NewLayer { id: "n9c0d1e2f".into(), shape: Shape::Path { points: vec![(10.0, 10.0), (40.0, 25.0), (70.0, 12.5)] } }
    }

    /// The element `id` in `html`, as written.
    fn element(html: &str, id: &str) -> String {
        let document = Document::from(html);
        let found = document.root().descendants().into_iter().find(|node| node.is_element() && node.attr(LAYER_ATTR).is_some_and(|attr| &*attr == id));
        found.map(|node| node.html().to_string()).unwrap_or_default()
    }

    /// Each tool's layer survives cleaning as it was written: placed, sized, with its id, and
    /// cleaning what was saved changes nothing.
    #[test]
    fn each_drawn_layer_is_clean_and_keeps_its_id() {
        for layer in [frame(), text("Book a time"), path()] {
            let out = apply(DOC, "root", &Change::Add(layer.clone())).unwrap();
            assert_eq!(html::clean(&out).html, out, "already clean");
            assert_eq!(html::prepare(&out).html, out, "saving again changes nothing");
            let written = element(&out, &layer.id);
            assert!(written.contains("position: absolute"), "{written}");
            assert!(html::layers(&out).iter().any(|each| each.id == layer.id), "{out}");
            assert!(element(&out, "root").contains("data-lf-id=\"note\""), "the rest stays");
        }
        let framed = element(&apply(DOC, "root", &Change::Add(frame())).unwrap(), "n1a2b3c4d");
        for kept in ["left: 24px", "top: 40.5px", "width: 120px", "height: 80px", "background-color: #ffffff"] {
            assert!(framed.contains(kept), "{kept} in {framed}");
        }
        let drawn = element(&apply(DOC, "root", &Change::Add(path())).unwrap(), "n9c0d1e2f");
        for kept in ["viewBox=\"0 0 64 19\"", "d=\"M2 2 L32 17 L62 4.5\"", "stroke=\"#1d1b19\"", "stroke-width=\"2\"", "fill=\"none\"", "left: 8px", "top: 8px"] {
            assert!(drawn.contains(kept), "{kept} in {drawn}");
        }
    }

    /// Text is only ever text: markup in it is written escaped, line breaks stay, Korean too.
    #[test]
    fn placed_text_is_escaped() {
        let out = apply(DOC, "root", &Change::Add(text("<img src=x onerror=alert(1)>\n예약하기 & more"))).unwrap();
        let written = element(&out, "n5e6f7a8b");
        assert!(!out.contains("<img"), "{out}");
        assert!(written.contains("&lt;img src=x onerror=alert(1)&gt;\n예약하기 &amp; more"), "{written}");
        assert!(written.contains("white-space: pre"));
    }

    #[test]
    fn only_sane_layers_pass() {
        assert!(frame().valid() && text("x").valid() && path().valid());
        let with = |shape| NewLayer { id: "n1".into(), shape };
        for bad in [
            NewLayer { id: "bad id".into(), shape: frame().shape },
            NewLayer { id: String::new(), shape: frame().shape },
            with(Shape::Frame { x: f64::NAN, y: 0.0, width: 10.0, height: 10.0 }),
            with(Shape::Frame { x: 0.0, y: 0.0, width: 0.0, height: 10.0 }),
            with(Shape::Frame { x: 0.0, y: 0.0, width: 10.0, height: f64::INFINITY }),
            with(Shape::Frame { x: 1e9, y: 0.0, width: 10.0, height: 10.0 }),
            with(Shape::Text { x: 0.0, y: 0.0, text: "   ".into() }),
            with(Shape::Text { x: 0.0, y: 0.0, text: "a\u{0}b".into() }),
            with(Shape::Text { x: 0.0, y: 0.0, text: "가".repeat(TEXT_MAX + 1) }),
            with(Shape::Path { points: vec![(0.0, 0.0)] }),
            with(Shape::Path { points: vec![(0.0, 0.0); POINTS_MAX + 1] }),
            with(Shape::Path { points: vec![(0.0, 0.0), (f64::NAN, 1.0)] }),
            with(Shape::Path { points: vec![(-2000.0, 0.0), (20_000.0, 1.0)] }),
        ] {
            assert!(!bad.valid(), "{bad:?}");
            assert!(apply(DOC, "root", &Change::Add(bad)).is_err());
        }
    }

    /// A layer can't take an id the version already uses, nor be drawn into a locked one.
    #[test]
    fn taken_ids_and_locked_versions_are_refused() {
        let taken = NewLayer { id: "note".into(), shape: frame().shape };
        assert!(apply(DOC, "root", &Change::Add(taken)).unwrap_err().contains("already"));
        let locked = apply(DOC, "root", &Change::Locked(true)).unwrap();
        assert!(apply(&locked, "root", &Change::Add(frame())).unwrap_err().contains("locked"));
    }

    #[test]
    fn numbers_are_written_plainly() {
        assert_eq!((num(12.0), num(12.34), num(-0.04), num(0.25)), ("12".into(), "12.3".into(), "0".into(), "0.3".into()));
    }

    /// Drawn and saved through the version on disk at once: it keeps who drew the version, and
    /// what was written is already clean.
    #[test]
    fn a_drawn_layer_is_saved_to_the_version() {
        use crate::design::{Author, Draft, NewDesign, Target, create, edit::edit_layer, open, read_html, save_version};
        let dir = tempfile::tempdir().unwrap();
        let company = dir.path().join("co");
        std::fs::create_dir_all(company.join("projects/booking")).unwrap();
        std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
        create(&company, NewDesign { name: "X".into(), project: "booking".into(), created_from: None, first_page: None }).unwrap();
        save_version(&company, "x", "page-1", Draft { target: Target::Next, html: DOC, assets: None, title: None, author: Author::Bot("fern".into()) }).unwrap();
        for layer in [frame(), text("예약"), path()] {
            edit_layer(&company, "x", "page-1", "a", "root", &Change::Add(layer.clone())).unwrap();
            let a = open(&company, "x").unwrap().pages[0].version("a").unwrap().clone();
            assert_eq!(a.author, Author::Bot("fern".into()));
            let saved = read_html(&a).unwrap();
            assert!(html::layers(&saved).iter().any(|each| each.id == layer.id));
            assert_eq!(html::clean(&saved).html, saved, "what was written is already clean");
        }
    }
}
