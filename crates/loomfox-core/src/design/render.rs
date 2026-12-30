//! A version drawn as a picture: PNG or JPG at 1x, 2x or 3x, SVG, or PDF.
//!
//! What is drawn is always [`super::transfer::export_version`]'s document: the version cleaned
//! again, with its own images and fonts inline. WebKit lays it out the way the design canvas
//! does (a 360 px wide view, then as wide and tall as its content), with page scripts off,
//! nothing kept between runs, and a content policy that lets nothing load from anywhere. A PNG
//! or JPG is drawn again at its size, never scaled up from 1x; a PDF keeps text and shapes as
//! vectors on one page the size of the version; an SVG holds the document itself in a
//! `foreignObject`, which browsers show and many drawing apps don't.
//!
//! Drawing needs WebKit, so it works on macOS only, and only on the main thread: a [`Job`] is
//! started there and polled there until it is done. [`render_blocking`] polls it for a command
//! line, spinning the main run loop in between.

use std::path::Path;

use super::{Design, Version};

/// The most pixels a PNG or JPG may hold. WebKit drew 10000 × 10000 and 3000 × 31800 whole, and
/// 12000 × 12000 blank.
pub const PIXELS_MAX: f64 = 10_000.0 * 10_000.0;
/// The tallest or widest a PNG or JPG may be, in pixels (31800 was drawn whole).
pub const SIDE_MAX: f64 = 32_000.0;
/// How long a picture may take before it is given up.
pub const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// The canvas's paper, behind a version that paints no background of its own.
pub const PAPER: (u8, u8, u8) = (0xFB, 0xF8, 0xF3);
/// The width the canvas first lays a version out at, as `editor.js` does.
pub const START_WIDTH: f64 = 360.0;
pub const START_HEIGHT: f64 = 480.0;

/// What a version is exported as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Format {
    #[default]
    Png,
    Jpg,
    Svg,
    Pdf,
    /// The document itself, with its files inline ([`super::transfer::export_version`]).
    Html,
}

impl Format {
    /// The formats in the order the Export menu offers them.
    pub const ALL: [Format; 5] = [Format::Png, Format::Jpg, Format::Svg, Format::Pdf, Format::Html];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpg => "jpg",
            Format::Svg => "svg",
            Format::Pdf => "pdf",
            Format::Html => "html",
        }
    }

    /// As the menu and the help name it.
    pub fn label(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpg => "JPG",
            Format::Svg => "SVG",
            Format::Pdf => "PDF",
            Format::Html => "HTML",
        }
    }

    /// `png`, `jpg` or `jpeg`, `svg`, `pdf`, `html` or `htm`, in any case.
    pub fn parse(text: &str) -> Option<Format> {
        Some(match text.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "png" => Format::Png,
            "jpg" | "jpeg" => Format::Jpg,
            "svg" => Format::Svg,
            "pdf" => Format::Pdf,
            "html" | "htm" => Format::Html,
            _ => return None,
        })
    }

    /// The format a file's extension names, if any.
    pub fn of_path(path: &Path) -> Option<Format> {
        path.extension().and_then(|ext| ext.to_str()).and_then(Format::parse)
    }

    /// Drawn by WebKit rather than written as it is.
    pub fn drawn(self) -> bool {
        self != Format::Html
    }

    /// Has a size (1x, 2x, 3x): the pixel formats.
    pub fn scaled(self) -> bool {
        matches!(self, Format::Png | Format::Jpg)
    }
}

/// How many pixels a PNG or JPG gives each CSS pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scale(u8);

impl Default for Scale {
    fn default() -> Self {
        Scale(2)
    }
}

impl Scale {
    pub const ALL: [Scale; 3] = [Scale(1), Scale(2), Scale(3)];

    /// 1, 2 or 3.
    pub fn new(times: u8) -> Option<Scale> {
        (1..=3).contains(&times).then_some(Scale(times))
    }

    pub fn get(self) -> u8 {
        self.0
    }

    /// `1x`, `2x`, `3x`.
    pub fn label(self) -> String {
        format!("{}x", self.0)
    }
}

/// What one version's picture is called by default: `{design}-{page}-{version}.png`, with
/// `@2x` or `@3x` before the extension of a PNG or JPG drawn larger than 1x.
pub fn file_name(design: &Design, page: &str, version: &str, format: Format, scale: Scale) -> String {
    format!("{}-{page}-{version}{}.{}", design.id, suffix(format, scale), format.ext())
}

/// A version's path in a zip of pictures: `{design}/{page}/{version}.png`, from ids only.
pub fn zip_path(design: &Design, page: &str, version: &str, format: Format, scale: Scale) -> String {
    format!("{}/{page}/{version}{}.{}", design.id, suffix(format, scale), format.ext())
}

/// What a zip of several versions' pictures is called by default.
pub fn zip_name(design: &Design, page: &str, format: Format) -> String {
    format!("{}-{page}-{}.zip", design.id, format.ext())
}

fn suffix(format: Format, scale: Scale) -> String {
    if format.scaled() && scale.get() > 1 { format!("@{}", scale.label()) } else { String::new() }
}

/// The policy put first in a document drawn here: nothing loads from anywhere but the document
/// itself (its inline images, fonts and styles), and nothing in it runs.
pub const CSP: &str = "default-src 'none'; img-src data:; font-src data:; style-src 'unsafe-inline'; media-src data:";

/// `html` with [`CSP`] as the first thing in its head (its `id` lets the SVG take it out again).
pub fn guarded(html: &str) -> String {
    let meta = format!("<meta id=\"lf-csp\" http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">");
    let lower = html.to_ascii_lowercase();
    // After `<head …>` when there is one, else after the doctype, else first.
    if let Some(at) = find_tag(&lower, "<head")
        && let Some(end) = lower[at..].find('>')
    {
        let at = at + end + 1;
        return format!("{}{meta}{}", &html[..at], &html[at..]);
    }
    if lower.trim_start().starts_with("<!doctype")
        && let Some(end) = lower.find('>')
    {
        return format!("{}{meta}{}", &html[..end + 1], &html[end + 1..]);
    }
    format!("{meta}{html}")
}

/// Where tag `name` (`<head`) opens in `lower`, not mistaking `<header` for it.
fn find_tag(lower: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = lower[from..].find(name) {
        let at = from + at;
        match lower[at + name.len()..].chars().next() {
            Some(ch) if ch == '>' || ch == '/' || ch.is_ascii_whitespace() => return Some(at),
            _ => from = at + name.len(),
        }
    }
    None
}

/// An SVG `width` × `height` CSS pixels holding `xhtml` (the document as XML) in a
/// `foreignObject`, on the canvas's paper.
pub fn svg(xhtml: &str, width: f64, height: f64) -> String {
    let (w, h) = (width.ceil() as u64, height.ceil() as u64);
    let (r, g, b) = PAPER;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><rect width=\"{w}\" height=\"{h}\" fill=\"#{r:02X}{g:02X}{b:02X}\"/><foreignObject x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\">{xhtml}</foreignObject></svg>"
    )
}

/// Why a picture of `width` × `height` CSS pixels at `scale` can't be drawn, if it can't.
pub fn too_big(width: f64, height: f64, format: Format, scale: Scale) -> Option<String> {
    if !format.scaled() {
        return None;
    }
    let s = f64::from(scale.get());
    let (pw, ph) = (width * s, height * s);
    if pw > SIDE_MAX || ph > SIDE_MAX || pw * ph > PIXELS_MAX {
        return Some(format!(
            "This version is too big for a {} at {} ({} × {} pixels). Try a smaller size, or PDF.",
            format.label(),
            scale.label(),
            pw.round() as u64,
            ph.round() as u64
        ));
    }
    None
}

/// The script that measures a document as the canvas does (`measure` in `editor.js`): the right
/// and bottom edges of the body's children, plus the body's own right and bottom margins, at
/// least 40 px each way. Gives `"width,height"`, or [`FONTS_LOADING`] while the document's own
/// fonts are still loading.
pub const MEASURE_JS: &str = "(function(){if(document.fonts&&document.fonts.status!=='loaded')return 'fonts';var b=document.body;if(!b)return '360,480';var r=0,h=0;for(var i=0;i<b.children.length;i++){var q=b.children[i].getBoundingClientRect();r=Math.max(r,q.right);h=Math.max(h,q.bottom)}var s=getComputedStyle(b);return Math.max(40,Math.ceil(r+(parseFloat(s.marginRight)||0)))+','+Math.max(40,Math.ceil(h+(parseFloat(s.marginBottom)||0)))})()";

/// What [`MEASURE_JS`] gives while fonts load.
pub const FONTS_LOADING: &str = "fonts";

/// The script that gives the document as XML for an SVG, without the policy [`guarded`] put in.
pub const XHTML_JS: &str = "(function(){var m=document.getElementById('lf-csp');if(m)m.remove();return new XMLSerializer().serializeToString(document.documentElement)})()";

/// `"width,height"` from [`MEASURE_JS`].
pub fn parse_size(text: &str) -> Option<(f64, f64)> {
    let (w, h) = text.split_once(',')?;
    let (w, h) = (w.trim().parse::<f64>().ok()?, h.trim().parse::<f64>().ok()?);
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

/// A picture being drawn: started and polled on the main thread.
pub struct Job {
    #[cfg(target_os = "macos")]
    inner: webkit::Job,
}

impl Job {
    /// Starts drawing `html` (an exported version's document) as `format`; it must be drawn.
    /// Fails off macOS, or off the main thread.
    pub fn start(html: &str, format: Format, scale: Scale) -> Result<Job, String> {
        if !format.drawn() {
            return Err("HTML is written as it is, not drawn.".into());
        }
        #[cfg(target_os = "macos")]
        {
            webkit::Job::start(&guarded(html), format, scale).map(|inner| Job { inner })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (html, scale);
            Err(UNSUPPORTED.into())
        }
    }

    /// The picture's bytes once it is drawn, or why it couldn't be; None while it is still going.
    pub fn poll(&mut self) -> Option<Result<Vec<u8>, String>> {
        #[cfg(target_os = "macos")]
        {
            self.inner.poll()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Some(Err(UNSUPPORTED.into()))
        }
    }
}

/// Why nothing is drawn on this system.
pub const UNSUPPORTED: &str = "Pictures of a design can only be made on macOS for now. HTML works everywhere.";

/// Whether pictures can be drawn on this system.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// A version drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
    pub bytes: Vec<u8>,
    /// Files it names that couldn't be put in, as [`super::transfer::Exported::missing`].
    pub missing: Vec<String>,
}

/// Draws `version` as `format` and waits for it, spinning the main run loop: for a command
/// line, on its main thread.
pub fn render_blocking(version: &Version, format: Format, scale: Scale) -> Result<Rendered, String> {
    let exported = super::transfer::export_version(version)?;
    let mut job = Job::start(&exported.html, format, scale)?;
    loop {
        if let Some(done) = job.poll() {
            return done.map(|bytes| Rendered { bytes, missing: exported.missing });
        }
        #[cfg(target_os = "macos")]
        webkit::spin(0.01);
    }
}

/// Every ready version of `design` (or the ones `only` names, as (page, version) ids) drawn as
/// `format` ([`render_blocking`]) into one zip, each at [`zip_path`].
pub fn render_design_blocking(design: &Design, only: Option<&[(String, String)]>, format: Format, scale: Scale) -> Result<super::transfer::ExportedDesign, String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut missing = Vec::new();
    for page in &design.pages {
        for version in &page.versions {
            let wanted = only.is_none_or(|only| only.iter().any(|(p, v)| *p == page.id && *v == version.id));
            if !wanted || version.state != super::VersionState::Ready || super::version_label(&version.id).is_none() || !super::plain_id(&page.id) {
                continue;
            }
            let drawn = render_blocking(version, format, scale).map_err(|error| format!("Version {} of {}: {error}", version.label, page.name))?;
            let name = zip_path(design, &page.id, &version.id, format, scale);
            missing.extend(drawn.missing.iter().map(|file| format!("{name}: {file}")));
            entries.push((name, drawn.bytes));
        }
    }
    if entries.is_empty() {
        return Err("Nothing to export: no version is ready yet.".into());
    }
    let files = entries.iter().map(|(name, _)| name.clone()).collect();
    Ok(super::transfer::ExportedDesign { zip: super::transfer::zip(&entries), files, missing })
}

#[cfg(target_os = "macos")]
mod webkit;

#[cfg(test)]
mod tests;
