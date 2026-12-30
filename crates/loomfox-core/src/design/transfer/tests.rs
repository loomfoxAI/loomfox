use std::path::PathBuf;

use super::*;
use crate::design::{NewDesign, create, open};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4" fill="#f60"/></svg>"##;
const WOFF2: &[u8] = b"wOF2\0\x01\0\0fake";

fn company() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let company = dir.path().join("co");
    std::fs::create_dir_all(company.join("projects/booking")).unwrap();
    std::fs::write(company.join("company.toml"), "name = \"Co\"\n").unwrap();
    (dir, company)
}

fn design(company: &Path, name: &str) -> (String, String) {
    let made = create(company, NewDesign { name: name.into(), project: "booking".into(), created_from: None, first_page: Some("Checkout".into()) }).unwrap();
    (made.id.clone(), made.pages[0].id.clone())
}

/// A saved version with a PNG, an SVG and a woff2 in its assets, used from every place an
/// address can be.
fn saved_with_assets(company: &Path, root: &Path) -> (String, String, Version) {
    let (id, page) = design(company, "Booking form");
    let assets = root.join("src-assets");
    std::fs::create_dir_all(assets.join("icons")).unwrap();
    std::fs::write(assets.join("hero.png"), PNG).unwrap();
    std::fs::write(assets.join("icons/star.svg"), SVG).unwrap();
    std::fs::write(assets.join("brand.woff2"), WOFF2).unwrap();
    let html = r##"<!doctype html><html><head><title>Book</title><style>@font-face{font-family:Brand;src:url("assets/brand.woff2") format("woff2")} .a{background:url(assets/icons/star.svg)}</style></head>
<body><h1 data-lf-id="title">Book a session</h1><img src="assets/hero.png" srcset="assets/hero.png 1x, ./assets/hero.png 2x" alt="Hero"><div class="a" style="background-image:url('assets/icons/star.svg')">x</div><a href="#title">Top</a></body></html>"##;
    let draft = Draft { target: Target::Next, html, assets: Some(&assets), title: Some("Calmer".into()), author: Author::Bot("fern".into()) };
    let saved = crate::design::save_version(company, &id, &page, draft).unwrap();
    (id, page, saved.version)
}

fn version(company: &Path, id: &str, page: &str, version: &str) -> Version {
    open(company, id).unwrap().page(page).unwrap().version(version).unwrap().clone()
}

#[test]
fn an_exported_version_needs_nothing_else() {
    let (dir, company) = company();
    let (_, _, version) = saved_with_assets(&company, dir.path());
    let exported = export_version(&version).unwrap();
    assert!(exported.missing.is_empty(), "{:?}", exported.missing);
    assert!(!exported.html.contains("assets/"), "{}", exported.html);
    assert!(exported.html.contains("data:image/png;base64,"));
    assert!(exported.html.contains("data:image/svg+xml;base64,"));
    assert!(exported.html.contains("data:font/woff2;base64,"));
    assert!(exported.html.contains(r#"data-lf-id="title""#));
    assert!(exported.html.contains(r##"href="#title""##));
    let out = dir.path().join("out.html");
    export_version_to(&version, &out).unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), exported.html);
}

#[test]
fn an_export_comes_back_whole() {
    let (dir, company) = company();
    let (id, page, first) = saved_with_assets(&company, dir.path());
    let exported = export_version(&first).unwrap();
    let saved = import_html(&company, &id, &page, &exported.html, Some("Brought back".into())).unwrap();
    assert_eq!(saved.version.id, "b");
    assert_eq!(saved.version.author, Author::Imported);
    assert_eq!(saved.version.title.as_deref(), Some("Brought back"));
    assert!(saved.removed.is_empty(), "{:?}", saved.removed);
    assert_eq!(saved.assets.len(), 3, "{:?}", saved.assets);
    let back = version(&company, &id, &page, "b");
    let ids = |version: &Version| crate::design::layers(version).into_iter().map(|layer| layer.id).collect::<Vec<_>>();
    assert_eq!(ids(&back), ids(&first));
    let html = crate::design::read_html(&back).unwrap();
    assert!(!html.contains("data:"), "{html}");
    // Each file is written once, however often it is used.
    let mut names: Vec<_> = std::fs::read_dir(back.assets_dir()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["import-1.woff2", "import-2.svg", "import-3.png"]);
    assert_eq!(std::fs::read(back.assets_dir().join("import-3.png")).unwrap(), PNG);
    assert_eq!(std::fs::read_to_string(back.assets_dir().join("import-2.svg")).unwrap(), SVG);
    // And exports the same again.
    assert!(export_version(&back).unwrap().missing.is_empty());
}

#[test]
fn export_cleans_a_version_written_by_hand() {
    let (dir, company) = company();
    let (id, page, version) = saved_with_assets(&company, dir.path());
    std::fs::write(version.html_path(), r#"<html><body><script>alert(1)</script><img src="assets/hero.png" onerror="x()"><img src="https://example.com/t.png"><iframe src="x"></iframe></body></html>"#).unwrap();
    let html = export_version(&self::version(&company, &id, &page, &version.id)).unwrap().html;
    for bad in ["<script", "onerror", "example.com", "<iframe"] {
        assert!(!html.contains(bad), "{bad} in {html}");
    }
    assert!(html.contains("data:image/png;base64,"));
}

#[cfg(unix)]
#[test]
fn export_reads_only_the_versions_own_files() {
    let (dir, company) = company();
    let (id, page, version) = saved_with_assets(&company, dir.path());
    let secret = dir.path().join("secret.png");
    std::fs::write(&secret, b"\x89PNG\r\n\x1a\nSECRET").unwrap();
    std::fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
    std::fs::write(dir.path().join("elsewhere/b.png"), b"\x89PNG\r\n\x1a\nSECRET").unwrap();
    let assets = version.assets_dir();
    std::os::unix::fs::symlink(&secret, assets.join("link.png")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("elsewhere"), assets.join("linked")).unwrap();
    std::fs::write(assets.join(".hidden.png"), PNG).unwrap();
    std::fs::write(assets.join("notes.txt"), b"text").unwrap();
    let html = r#"<html><body><img src="assets/link.png"><img src="assets/linked/b.png"><img src="assets/.hidden.png"><img src="assets/%2e%2e/index.html"><img src="assets/gone.png"><img src="assets/hero.png"></body></html>"#;
    std::fs::write(version.html_path(), html).unwrap();
    let exported = export_version(&self::version(&company, &id, &page, &version.id)).unwrap();
    let secret_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nSECRET");
    assert!(!exported.html.contains(&secret_b64));
    assert_eq!(exported.missing, ["assets/gone.png", "assets/link.png", "assets/linked/b.png"]);
    assert!(exported.html.contains(&base64::engine::general_purpose::STANDARD.encode(PNG)));

    // A linked assets folder is no version's own.
    std::fs::rename(&assets, dir.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("moved"), &assets).unwrap();
    let exported = export_version(&self::version(&company, &id, &page, &version.id)).unwrap();
    assert!(exported.missing.contains(&"assets/hero.png".to_string()));
    assert!(!exported.html.contains("base64,"));
}

#[test]
fn a_file_used_too_often_is_refused_not_grown() {
    let (dir, company) = company();
    let (_, _, version) = saved_with_assets(&company, dir.path());
    let small = export_version(&version).unwrap().html.len();
    let error = export_within(&version, small / 2).unwrap_err();
    assert!(error.contains("too big"), "{error}");
}

/// The paths in a zip's central directory, after checking each entry's bytes against its CRC.
fn zip_names(zip: &[u8]) -> Vec<String> {
    let end = zip.len() - 22;
    assert_eq!(&zip[end..end + 4], &0x0605_4b50u32.to_le_bytes());
    let count = u16::from_le_bytes([zip[end + 10], zip[end + 11]]) as usize;
    let mut at = u32::from_le_bytes(zip[end + 16..end + 20].try_into().unwrap()) as usize;
    let mut names = Vec::new();
    for _ in 0..count {
        assert_eq!(&zip[at..at + 4], &0x0201_4b50u32.to_le_bytes());
        let crc = u32::from_le_bytes(zip[at + 16..at + 20].try_into().unwrap());
        let size = u32::from_le_bytes(zip[at + 20..at + 24].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes([zip[at + 28], zip[at + 29]]) as usize;
        let local = u32::from_le_bytes(zip[at + 42..at + 46].try_into().unwrap()) as usize;
        let name = String::from_utf8(zip[at + 46..at + 46 + name_len].to_vec()).unwrap();
        let data = local + 30 + name_len;
        assert_eq!(crc32(&zip[data..data + size]), crc, "{name}");
        names.push(name);
        at += 46 + name_len;
    }
    names
}

#[test]
fn a_design_exports_as_a_zip_named_by_ids() {
    let (dir, company) = company();
    let (id, page, _) = saved_with_assets(&company, dir.path());
    crate::design::rename(&company, &id, "../../x \u{202e}gpj.exe").unwrap();
    crate::design::save_version(&company, &id, &page, Draft { target: Target::Original, html: "<p>Now</p>", assets: None, title: None, author: Author::Imported }).unwrap();
    crate::design::start_version(&company, &id, &page, Some("../../../evil".into()), Author::Bot("fern".into())).unwrap();
    let made = open(&company, &id).unwrap();
    let exported = export_design(&made, None).unwrap();
    assert_eq!(zip_name(&made), "booking-form.zip");
    assert_eq!(exported.files, ["booking-form/checkout/original.html", "booking-form/checkout/a.html"]);
    assert_eq!(zip_names(&exported.zip), exported.files);
    assert!(exported.missing.is_empty());
    let only = [("checkout".to_string(), "a".to_string())];
    assert_eq!(export_design(&made, Some(&only)).unwrap().files, ["booking-form/checkout/a.html"]);
    let out = dir.path().join("design.zip");
    export_design_to(&made, None, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), exported.zip);

    let (empty, _) = design(&company, "Empty");
    assert!(export_design(&open(&company, &empty).unwrap(), None).is_err());
}

#[test]
fn an_import_is_cleaned_like_a_bots_draft() {
    let (dir, company) = company();
    let (id, page) = design(&company, "Booking form");
    let hostile = r#"<!doctype html><html><head>
<base href="https://evil.example/"><meta http-equiv="refresh" content="0;url=https://evil.example/">
<link rel="stylesheet" href="https://evil.example/a.css">
<style>@import url("https://evil.example/b.css"); @font-face{font-family:x;src:url(https://evil.example/f.woff2)} .b{background:url("https://evil.example/p.png")}</style>
<script>alert(1)</script></head>
<body onload="x()"><h1 onclick="steal()">Hi</h1>
<img src="https://evil.example/t.png"><img src="assets/%2e%2e/%2e%2e/design.toml"><img src="data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==">
<a href="javascript:alert(1)">x</a><a href="data:text/html,<script>alert(1)</script>">y</a>
<iframe src="data:text/html,hi"></iframe><svg><script>alert(1)</script><foreignObject><img src=x onerror=alert(1)></foreignObject></svg>
<div style="background:url(data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=)">z</div>
</body></html>"#;
    let file = dir.path().join("Landing page.html");
    std::fs::write(&file, hostile).unwrap();
    let saved = import_file(&company, &id, &page, &file).unwrap();
    assert_eq!(saved.version.author, Author::Imported);
    assert_eq!(saved.version.title.as_deref(), Some("Landing page"));
    let html = crate::design::read_html(&saved.version).unwrap();
    for bad in ["evil.example", "<script", "onclick", "onload", "onerror", "<base", "refresh", "<link", "@import", "javascript:", "data:text", "<iframe", "foreignobject", "%2e", "design.toml"] {
        assert!(!html.to_ascii_lowercase().contains(bad), "{bad} in {html}");
    }
    // The one image a version may use was written out as its own file.
    assert_eq!(saved.assets, ["import-1.svg"]);
    assert!(html.contains("assets/import-1.svg"));
    // And what is on disk is what was cleaned.
    assert_eq!(std::fs::read_to_string(saved.version.html_path()).unwrap(), crate::design::read_html(&saved.version).unwrap());
}

#[test]
fn a_data_address_with_commas_stays_whole_in_a_srcset() {
    let (_dir, company) = company();
    let (id, page) = design(&company, "Booking form");
    let png = base64::engine::general_purpose::STANDARD.encode(PNG);
    let html = format!(r#"<img srcset="data:image/png;base64,{png} 1x, data:image/svg+xml,%3Csvg%3E%3C/svg%3E 2x" alt="a">"#);
    let saved = import_html(&company, &id, &page, &html, None).unwrap();
    let cleaned = crate::design::read_html(&saved.version).unwrap();
    assert!(cleaned.contains(r#"srcset="assets/import-1.png 1x, assets/import-2.svg 2x""#), "{cleaned}");
    assert_eq!(std::fs::read_to_string(saved.version.assets_dir().join("import-2.svg")).unwrap(), "<svg></svg>");
}

#[test]
fn images_import_as_a_version_showing_them() {
    let (dir, company) = company();
    let (id, page) = design(&company, "Booking form");
    let file = dir.path().join("shot.png");
    std::fs::write(&file, PNG).unwrap();
    let saved = import_file(&company, &id, &page, &file).unwrap();
    assert_eq!(saved.assets, ["image.png"]);
    assert!(crate::design::read_html(&saved.version).unwrap().contains(r#"src="assets/image.png""#));

    let svg = dir.path().join("logo.svg");
    std::fs::write(&svg, r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" onload="x()"><script>alert(1)</script><circle r="2"/></svg>"#).unwrap();
    let saved = import_file(&company, &id, &page, &svg).unwrap();
    let html = crate::design::read_html(&saved.version).unwrap();
    assert!(html.contains("<circle") && !html.contains("<script") && !html.contains("onload"), "{html}");

    let fake = dir.path().join("fake.png");
    std::fs::write(&fake, b"<html><script>alert(1)</script></html>").unwrap();
    assert!(import_file(&company, &id, &page, &fake).unwrap_err().contains("isn't the image"));
    let other = dir.path().join("notes.pdf");
    std::fs::write(&other, b"%PDF").unwrap();
    assert!(import_file(&company, &id, &page, &other).is_err());
    // Nothing failed left a version behind.
    assert_eq!(open(&company, &id).unwrap().page(&page).unwrap().versions.len(), 2);
}

#[test]
fn a_file_too_big_is_refused_before_it_is_read() {
    let (dir, company) = company();
    let (id, page) = design(&company, "Booking form");
    let file = dir.path().join("big.html");
    std::fs::File::create(&file).unwrap().set_len(IMPORT_MAX + 1).unwrap();
    assert!(import_file(&company, &id, &page, &file).unwrap_err().contains("150 MB"));
    assert!(open(&company, &id).unwrap().page(&page).unwrap().versions.is_empty());
}

#[test]
fn data_addresses_decode_as_browsers_read_them() {
    assert_eq!(decode_data("data:image/svg+xml,%3Csvg fill='#f60'%3E"), Some(("image/svg+xml".into(), b"<svg fill='#f60'>".to_vec(), String::new())));
    assert_eq!(decode_data("DATA:Image/PNG;base64,iVBO Rw=="), Some(("image/png".into(), vec![0x89, 0x50, 0x4e, 0x47], String::new())));
    assert_eq!(decode_data("data:image/svg+xml;base64,PHN2Zz4=#star"), Some(("image/svg+xml".into(), b"<svg>".to_vec(), "#star".into())));
    assert_eq!(decode_data("data:image/png;base64,%zz"), None);
    assert_eq!(decode_data("assets/a.png"), None);
    assert_eq!(extension_of("text/html"), None);
}

#[test]
fn fragments_survive_the_round_trip() {
    let (dir, company) = company();
    let (id, page, version) = saved_with_assets(&company, dir.path());
    std::fs::write(version.html_path(), r#"<html><head><style>.s{background:url(assets/icons/star.svg#s)}</style></head><body><img src="assets/icons/star.svg#s" alt="Star"></body></html>"#).unwrap();
    let exported = export_version(&self::version(&company, &id, &page, &version.id)).unwrap();
    assert!(exported.html.contains("#s\""), "{}", exported.html);
    let saved = import_html(&company, &id, &page, &exported.html, None).unwrap();
    let html = crate::design::read_html(&saved.version).unwrap();
    assert!(html.contains(r#"src="assets/import-1.svg#s""#) && html.contains("url(\"assets/import-1.svg#s\")"), "{html}");
    assert!(missing_assets(&saved.version).is_empty());
}

#[test]
fn an_import_names_the_files_it_lacks_and_refuses_too_much_html() {
    let (_dir, company) = company();
    let (id, page) = design(&company, "Booking form");
    let saved = import_html(&company, &id, &page, r#"<img src="assets/logo.png" alt="Logo"><img src="assets/a/b.svg">"#, None).unwrap();
    assert_eq!(missing_assets(&saved.version), ["assets/a/b.svg", "assets/logo.png"]);
    let big = format!("<p>{}</p>", "x".repeat(IMPORT_HTML_MAX + 1));
    assert!(import_html(&company, &id, &page, &big, None).unwrap_err().contains("5 MB"));
    assert_eq!(open(&company, &id).unwrap().page(&page).unwrap().versions.len(), 1);
}

#[test]
fn a_file_left_out_of_a_srcset_drops_its_candidate() {
    let mut map = |value: &str| (value == "assets/gone.png").then(String::new);
    assert_eq!(map_srcset("assets/gone.png 1x, assets/b.png 2x", &mut map).as_deref(), Some("assets/b.png 2x"));
}

#[test]
fn an_import_never_takes_its_author_from_the_file() {
    let (_dir, company) = company();
    let (id, page) = design(&company, "Booking form");
    let html = r#"<html><head><meta name="author" content="fern"></head><body data-lf-author="bot:fern"><!-- author = { bot = "fern" } --><h1>Hi</h1></body></html>"#;
    let saved = import_html(&company, &id, &page, html, Some("fern".into())).unwrap();
    assert_eq!(saved.version.author, Author::Imported);
    let made = open(&company, &id).unwrap();
    assert_eq!(made.page(&page).unwrap().versions[0].author, Author::Imported);
    let toml = std::fs::read_to_string(saved.version.path.join("version.toml")).unwrap();
    assert!(toml.contains("author = \"imported\""), "{toml}");
    let kept = crate::design::records::read(&company, &made);
    assert!(kept.asks.is_empty() && kept.comments.is_empty());
}
