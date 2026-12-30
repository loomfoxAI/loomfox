//! Designs in and out of Loomfox: a version exported as one self-contained HTML file (its
//! images and fonts inline as `data:` addresses), a whole design as a zip of those files, and
//! an HTML file or an image imported as a new version of a page.
//!
//! Export starts from the version cleaned again ([`super::read_html`]), never its file as
//! written, and reads only regular files under the version's own `assets/` (no links, nothing
//! hidden, only images and fonts). Names in a zip come from ids, never from a name or a title.
//!
//! Import saves through [`super::save_version`], so what comes in is cleaned exactly like a
//! bot's draft. Before that, `data:` images and fonts in it are written out as files of a new
//! `assets/` folder and pointed at there, as a version can't hold SVG or fonts inline: so a
//! version exported here comes back whole.
//!
//! An imported version is always [`Author::Imported`]: nothing in the file (a name, a meta tag,
//! a comment) and nobody running the import, a bot included, sets who drew it, and an import
//! keeps no ask or bot id in Loomfox's records. There is no import of a whole design.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use dom_query::Document;

use super::html::{CSS_VALUED, tag_of};
use super::url::asset_path;
use super::{ASSET_FILES_MAX, ASSET_KINDS, ASSET_MAX, ASSETS_MAX, Author, Design, Draft, Saved, Target, Version, VersionState, plain_dir};

/// The most an exported version may weigh, its inline files counted each time they are used.
const EXPORT_MAX: usize = 150 * 1024 * 1024;
/// The most a whole design's zip may weigh.
const ZIP_MAX: usize = 500 * 1024 * 1024;
/// The most a file to import may weigh.
pub const IMPORT_MAX: u64 = 150 * 1024 * 1024;
/// The most an imported version's HTML may weigh once its `data:` files are written out: as
/// much as `loomfox design save` takes.
const IMPORT_HTML_MAX: usize = 5 * 1024 * 1024;

/// Files [`import_file`] takes, by extension.
pub const IMPORT_KINDS: &[&str] = &["html", "htm", "png", "jpg", "jpeg", "gif", "webp", "svg"];

/// A version exported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    /// The document, with its files inline.
    pub html: String,
    /// Files it names that couldn't be put in (gone, a link, not an image or a font, too big),
    /// by their path under the version: their addresses are left empty.
    pub missing: Vec<String>,
}

/// A design exported as a zip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportedDesign {
    pub zip: Vec<u8>,
    /// The files in it, by their path in the zip.
    pub files: Vec<String>,
    /// As [`Exported::missing`], each after its file's path in the zip.
    pub missing: Vec<String>,
}

/// The media type a file of extension `ext` is served as, for the kinds a version may use.
fn media_type(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => return None,
    })
}

/// The extension a `data:` address of media type `media` is written out with; None for any
/// kind a version may not use.
fn extension_of(media: &str) -> Option<&'static str> {
    Some(match media {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "font/woff" | "application/font-woff" | "application/x-font-woff" => "woff",
        "font/woff2" | "application/font-woff2" => "woff2",
        "font/ttf" | "application/x-font-ttf" | "application/font-sfnt" => "ttf",
        "font/otf" | "application/x-font-opentype" => "otf",
        _ => return None,
    })
}

/// The bytes of `rel` (`assets/…`, from [`asset_path`]) in `version`: every folder on the way a
/// plain folder in its parent, the file a regular file of a kind a version may use, within
/// [`ASSET_MAX`]. None otherwise.
fn read_asset(version: &Version, rel: &str) -> Option<Vec<u8>> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (file, folders) = parts.split_last()?;
    let mut dir = version.path.clone();
    for folder in folders {
        dir = plain_dir(&dir, folder)?;
    }
    let ext = Path::new(file).extension()?.to_str()?;
    if !ASSET_KINDS.contains(&ext.to_ascii_lowercase().as_str()) || file.starts_with('.') {
        return None;
    }
    let path = dir.join(file);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > ASSET_MAX {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    (bytes.len() as u64 <= ASSET_MAX).then_some(bytes)
}

/// Calls `map` on every address in `document` (`src`, `href`, `srcset`, CSS in `style` and the
/// other CSS-valued attributes, `<style>` sheets) and writes what it gives in its place.
fn map_document(document: &Document, map: &mut dyn FnMut(&str) -> Option<String>) {
    for node in document.root().descendants() {
        if !node.is_element() {
            continue;
        }
        let tag = tag_of(&node);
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
        let mut changed = false;
        let mut kept = Vec::with_capacity(attrs.len());
        for (written, name, value) in attrs {
            let new = match name.as_str() {
                "src" | "href" => map(value.trim()),
                "srcset" => map_srcset(&value, map),
                name if CSS_VALUED.contains(&name) => Some(super::css::map_addresses(&value, map)).filter(|new| *new != value),
                _ => None,
            };
            changed |= new.is_some();
            kept.push((written, new.unwrap_or(value)));
        }
        if changed {
            node.remove_all_attrs();
            for (written, value) in kept {
                node.set_attr(&written, &value);
            }
        }
        if tag == "style" {
            let text = node.text().to_string();
            let new = super::css::map_addresses(&text, map);
            if new != text {
                node.set_text(new.as_str());
            }
        }
    }
}

/// A `srcset` with its addresses mapped, read as a browser reads one (an address runs to white
/// space, so a `data:` address with commas in it stays whole); None when nothing changed.
fn map_srcset(value: &str, map: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let mut out = Vec::new();
    let mut changed = false;
    let mut rest = value;
    loop {
        rest = rest.trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == ',');
        if rest.is_empty() {
            break;
        }
        let end = rest.find(|ch: char| ch.is_ascii_whitespace()).unwrap_or(rest.len());
        let (mut url, after) = rest.split_at(end);
        let mut descriptor = "";
        rest = after;
        if url.ends_with(',') {
            url = url.trim_end_matches(',');
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            descriptor = rest[..end].trim();
            rest = &rest[end..];
        }
        let url = match map(url) {
            Some(new) if new.is_empty() => {
                // A file that couldn't be put in: no candidate, rather than one named by its descriptor.
                changed = true;
                continue;
            },
            Some(new) => {
                changed = true;
                new
            },
            None => url.to_string(),
        };
        out.push(if descriptor.is_empty() { url } else { format!("{url} {descriptor}") });
    }
    changed.then(|| out.join(", "))
}

/// Version `version` as one HTML file that needs nothing else: cleaned, with every file it
/// uses from its `assets/` put in as a `data:` address.
pub fn export_version(version: &Version) -> Result<Exported, String> {
    export_within(version, EXPORT_MAX)
}

fn export_within(version: &Version, most: usize) -> Result<Exported, String> {
    if version.state != VersionState::Ready {
        return Err(format!("Version {} isn't ready to export.", version.label));
    }
    let html = super::read_html(version).ok_or_else(|| format!("Version {} has nothing drawn.", version.label))?;
    let document = Document::from(html.as_str());
    let mut cache: HashMap<String, Option<String>> = HashMap::new();
    let mut missing: Vec<String> = Vec::new();
    let mut total = html.len();
    let mut too_big = false;
    map_document(&document, &mut |value: &str| {
        let rel = asset_path(value)?;
        let fragment = value.split_once('#').map(|(_, fragment)| format!("#{fragment}")).unwrap_or_default();
        let inline = cache
            .entry(rel.clone())
            .or_insert_with(|| {
                let bytes = read_asset(version, &rel)?;
                let media = media_type(Path::new(&rel).extension()?.to_str()?)?;
                Some(format!("data:{media};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
            })
            .clone();
        match inline {
            Some(_) if too_big => Some(String::new()),
            Some(inline) => {
                total += inline.len();
                too_big = total > most;
                Some(format!("{inline}{fragment}"))
            },
            None => {
                if !missing.contains(&rel) {
                    missing.push(rel);
                }
                Some(String::new())
            },
        }
    });
    if too_big {
        return Err(format!("Version {} is too big for one file (over {} MB with its images and fonts).", version.label, most / (1024 * 1024)));
    }
    missing.sort();
    Ok(Exported { html: document.html().to_string(), missing })
}

/// Writes [`export_version`] to `out`, in place of what is there.
pub fn export_version_to(version: &Version, out: &Path) -> Result<Exported, String> {
    let exported = export_version(version)?;
    crate::write_atomic(out, exported.html.as_bytes()).map_err(|error| format!("Couldn't write {}: {error}", out.display()))?;
    Ok(exported)
}

/// The zip's path of a version: `{design}/{page}/{version}.html`, from ids only.
pub fn zip_path(design: &Design, page: &str, version: &str) -> String {
    format!("{}/{page}/{version}.html", design.id)
}

/// What a design's export is called by default: its id, `.zip`.
pub fn zip_name(design: &Design) -> String {
    format!("{}.zip", design.id)
}

/// What one version's export is called by default: `{design}-{page}-{version}.html`.
pub fn html_name(design: &Design, page: &str, version: &str) -> String {
    format!("{}-{page}-{version}.html", design.id)
}

/// Every ready version of `design` (or of the versions `only` names, as (page, version) ids)
/// exported ([`export_version`]) into one zip, each at [`zip_path`].
pub fn export_design(design: &Design, only: Option<&[(String, String)]>) -> Result<ExportedDesign, String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut missing = Vec::new();
    let mut total = 0usize;
    for page in &design.pages {
        if !super::plain_id(&page.id) {
            continue;
        }
        for version in &page.versions {
            let wanted = only.is_none_or(|only| only.iter().any(|(p, v)| *p == page.id && *v == version.id));
            if !wanted || version.state != VersionState::Ready || super::version_label(&version.id).is_none() {
                continue;
            }
            let exported = export_version(version)?;
            let name = zip_path(design, &page.id, &version.id);
            missing.extend(exported.missing.iter().map(|file| format!("{name}: {file}")));
            total += exported.html.len();
            if total > ZIP_MAX {
                return Err("The design is too big for one zip (over 500 MB).".into());
            }
            entries.push((name, exported.html.into_bytes()));
        }
    }
    if entries.is_empty() {
        return Err("Nothing to export: no version is ready yet.".into());
    }
    let files = entries.iter().map(|(name, _)| name.clone()).collect();
    Ok(ExportedDesign { zip: zip(&entries), files, missing })
}

/// Writes [`export_design`] to `out`, in place of what is there.
pub fn export_design_to(design: &Design, only: Option<&[(String, String)]>, out: &Path) -> Result<ExportedDesign, String> {
    let exported = export_design(design, only)?;
    crate::write_atomic(out, &exported.zip).map_err(|error| format!("Couldn't write {}: {error}", out.display()))?;
    Ok(exported)
}

/// A zip of `entries` (path, bytes), stored as they are: the smallest a zip reader takes.
pub fn zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    // 1980-01-01 00:00, the first time a zip can hold.
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = (1 << 5) | 1;
    // Names are UTF-8.
    const FLAGS: u16 = 1 << 11;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, bytes) in entries {
        let offset = out.len() as u32;
        let crc = crc32(bytes);
        let (size, name_len) = (bytes.len() as u32, name.len() as u16);
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        for field in [20u16, FLAGS, 0, DOS_TIME, DOS_DATE] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        for field in [crc, size, size] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(bytes);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        for field in [20u16, 20, FLAGS, 0, DOS_TIME, DOS_DATE] {
            central.extend_from_slice(&field.to_le_bytes());
        }
        for field in [crc, size, size] {
            central.extend_from_slice(&field.to_le_bytes());
        }
        for field in [name_len, 0, 0, 0, 0] {
            central.extend_from_slice(&field.to_le_bytes());
        }
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let (start, count) = (out.len() as u32, entries.len() as u16);
    let size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    for field in [0u16, 0, count, count] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// The media type and bytes of a `data:` address, and the `#fragment` after base64 data (as
/// export writes `assets/icons.svg#star`); None when it is none or doesn't decode.
fn decode_data(value: &str) -> Option<(String, Vec<u8>, String)> {
    let value = value.trim();
    let rest = value.get(..5).filter(|scheme| scheme.eq_ignore_ascii_case("data:")).map(|_| &value[5..])?;
    let (header, data) = rest.split_once(',')?;
    let mut params = header.split(';');
    let media = params.next()?.trim().to_ascii_lowercase();
    let base64 = params.any(|param| param.trim().eq_ignore_ascii_case("base64"));
    if !base64 {
        // Not split at `#`: SVG written out often holds a raw colour (`#f60`).
        return Some((media, percent_decode_bytes(data)?, String::new()));
    }
    let (data, fragment) = match data.split_once('#') {
        Some((data, fragment)) => (data, format!("#{fragment}")),
        None => (data, String::new()),
    };
    let bytes = percent_decode_bytes(data)?;
    let text: Vec<u8> = bytes.into_iter().filter(|byte| !byte.is_ascii_whitespace()).collect();
    let engine = base64::engine::general_purpose::STANDARD;
    let decoded = engine.decode(&text).or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&text)).ok()?;
    Some((media, decoded, fragment))
}

fn percent_decode_bytes(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            out.push(u8::from_str_radix(text.get(at + 1..at + 3)?, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    Some(out)
}

/// `html` saved as a new version of `page` by [`super::save_version`], marked imported, with
/// its `data:` images and fonts written out as files of its `assets/` first (within the limits
/// of one version's assets; past them they stay as written, and cleaning decides).
pub fn import_html(company: &Path, design: &str, page: &str, html: &str, title: Option<String>) -> Result<Saved, String> {
    let assets = tempfile::tempdir().map_err(|error| format!("Couldn't make a folder for the import: {error}"))?;
    let document = Document::from(html);
    let mut written: HashMap<Vec<u8>, String> = HashMap::new();
    let mut total = 0u64;
    let mut failed: Option<String> = None;
    map_document(&document, &mut |value: &str| {
        if !value.trim_start().get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:")) {
            return None;
        }
        let (media, bytes, fragment) = decode_data(value)?;
        let ext = extension_of(&media)?;
        if let Some(name) = written.get(&bytes) {
            return Some(format!("assets/{name}{fragment}"));
        }
        let size = bytes.len() as u64;
        if size > ASSET_MAX || total + size > ASSETS_MAX || written.len() >= ASSET_FILES_MAX {
            return None;
        }
        let name = format!("import-{}.{ext}", written.len() + 1);
        if let Err(error) = std::fs::write(assets.path().join(&name), &bytes) {
            failed.get_or_insert_with(|| format!("Couldn't write a file of the import: {error}"));
            return None;
        }
        total += size;
        written.insert(bytes, name.clone());
        Some(format!("assets/{name}{fragment}"))
    });
    if let Some(error) = failed {
        return Err(error);
    }
    let html = document.html().to_string();
    if html.len() > IMPORT_HTML_MAX {
        return Err("The HTML to import may be at most 5 MB besides its images and fonts.".into());
    }
    let title = title.map(|title| super::one_line(&title, super::BRIEF_TITLE_CHARS)).filter(|title| !title.is_empty());
    let draft = Draft { target: Target::Next, html: &html, assets: (!written.is_empty()).then_some(assets.path()), title, author: Author::Imported };
    super::save_version(company, design, page, draft)
}

/// The files under `assets/` that `version`'s HTML names and it doesn't hold (or holds as a
/// link, or as anything but an image or a font): an imported page that used its own `assets/`
/// folder shows these as broken.
pub fn missing_assets(version: &Version) -> Vec<String> {
    let Some(html) = super::read_html(version) else { return Vec::new() };
    let document = Document::from(html.as_str());
    let mut missing: Vec<String> = Vec::new();
    map_document(&document, &mut |value: &str| {
        let rel = asset_path(value)?;
        if !missing.contains(&rel) && read_asset_meta(version, &rel).is_none() {
            missing.push(rel);
        }
        None
    });
    missing.sort();
    missing
}

/// [`read_asset`]'s checks without reading the file.
fn read_asset_meta(version: &Version, rel: &str) -> Option<()> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (file, folders) = parts.split_last()?;
    let mut dir = version.path.clone();
    for folder in folders {
        dir = plain_dir(&dir, folder)?;
    }
    let ext = Path::new(file).extension()?.to_str()?;
    if !ASSET_KINDS.contains(&ext.to_ascii_lowercase().as_str()) || file.starts_with('.') {
        return None;
    }
    let meta = std::fs::symlink_metadata(dir.join(file)).ok()?;
    (meta.file_type().is_file() && meta.len() <= ASSET_MAX).then_some(())
}

/// Whether `bytes` start as an image of kind `ext` does.
fn looks_like(ext: &str, bytes: &[u8]) -> bool {
    match ext {
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

/// The file at `file` imported as a new version of `page`, titled by its name: an HTML file as
/// [`import_html`]; a PNG, JPEG, GIF or WebP as a version showing that image; an SVG drawn in
/// the version itself, cleaned like the rest.
pub fn import_file(company: &Path, design: &str, page: &str, file: &Path) -> Result<Saved, String> {
    let meta = std::fs::metadata(file).map_err(|error| format!("Can't read {}: {error}", file.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", file.display()));
    }
    if meta.len() > IMPORT_MAX {
        return Err("A file to import may be at most 150 MB.".into());
    }
    let ext = file.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !IMPORT_KINDS.contains(&ext.as_str()) {
        return Err("Loomfox imports HTML files and PNG, JPEG, GIF, WebP and SVG images.".into());
    }
    let title = file.file_stem().and_then(|stem| stem.to_str()).map(str::to_string);
    let bytes = std::fs::read(file).map_err(|error| format!("Can't read {}: {error}", file.display()))?;
    if bytes.len() as u64 > IMPORT_MAX {
        return Err("A file to import may be at most 150 MB.".into());
    }
    let text = || String::from_utf8(bytes.clone()).map_err(|_| format!("{} isn't UTF-8 text.", file.display()));
    match ext.as_str() {
        "html" | "htm" => import_html(company, design, page, &text()?, title),
        "svg" => {
            let html = format!("<!doctype html><html><head><style>body{{margin:0}}svg{{display:block;max-width:100%;height:auto}}</style></head><body>{}</body></html>", text()?);
            import_html(company, design, page, &html, title)
        },
        _ => {
            if bytes.len() as u64 > ASSET_MAX {
                return Err("An image to import may be at most 20 MB.".into());
            }
            if !looks_like(&ext, &bytes) {
                return Err(format!("{} isn't the image its name says.", file.display()));
            }
            let assets = tempfile::tempdir().map_err(|error| format!("Couldn't make a folder for the import: {error}"))?;
            let name = format!("image.{ext}");
            std::fs::write(assets.path().join(&name), &bytes).map_err(|error| format!("Couldn't write a file of the import: {error}"))?;
            let html = format!(
                "<!doctype html><html><head><style>body{{margin:0}}img{{display:block;max-width:100%;height:auto}}</style></head><body><img src=\"assets/{name}\" alt=\"\"></body></html>"
            );
            let title = title.map(|title| super::one_line(&title, super::BRIEF_TITLE_CHARS)).filter(|title| !title.is_empty());
            let draft = Draft { target: Target::Next, html: &html, assets: Some(assets.path()), title, author: Author::Imported };
            super::save_version(company, design, page, draft)
        },
    }
}

#[cfg(test)]
mod tests;
