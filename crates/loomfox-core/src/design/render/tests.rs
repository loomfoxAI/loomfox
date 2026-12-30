use std::path::Path;

use super::*;

#[test]
fn formats_parse_from_names_and_extensions() {
    assert_eq!(Format::parse("PNG"), Some(Format::Png));
    assert_eq!(Format::parse("jpeg"), Some(Format::Jpg));
    assert_eq!(Format::parse(".svg"), Some(Format::Svg));
    assert_eq!(Format::parse("htm"), Some(Format::Html));
    assert_eq!(Format::parse("gif"), None);
    assert_eq!(Format::of_path(Path::new("out/a.PDF")), Some(Format::Pdf));
    assert_eq!(Format::of_path(Path::new("out/a")), None);
    for format in Format::ALL {
        assert_eq!(Format::parse(format.ext()), Some(format));
    }
}

#[test]
fn only_pixel_formats_have_a_size() {
    assert!(Format::Png.scaled() && Format::Jpg.scaled());
    assert!(!Format::Svg.scaled() && !Format::Pdf.scaled() && !Format::Html.scaled());
    assert!(!Format::Html.drawn());
    assert_eq!(Scale::new(0), None);
    assert_eq!(Scale::new(4), None);
    assert_eq!(Scale::default().get(), 2);
    assert_eq!(Scale::ALL.map(Scale::label), ["1x", "2x", "3x"]);
}

fn design() -> Design {
    Design { id: "booking".into(), name: "Booking".into(), project: "web".into(), created: String::new(), created_from: None, uid: String::new(), path: Default::default(), pages: Vec::new() }
}

#[test]
fn file_names_come_from_ids_and_say_their_size() {
    let made = design();
    let two = Scale::new(2).unwrap();
    let one = Scale::new(1).unwrap();
    assert_eq!(file_name(&made, "main", "a", Format::Png, two), "booking-main-a@2x.png");
    assert_eq!(file_name(&made, "main", "a", Format::Jpg, one), "booking-main-a.jpg");
    // A size means nothing to SVG and PDF, so their names never carry one.
    assert_eq!(file_name(&made, "main", "a", Format::Pdf, two), "booking-main-a.pdf");
    assert_eq!(zip_path(&made, "main", "b", Format::Png, Scale::new(3).unwrap()), "booking/main/b@3x.png");
    assert_eq!(zip_name(&made, "main", Format::Svg), "booking-main-svg.zip");
}

#[test]
fn the_policy_goes_first_in_the_head() {
    let doc = "<!doctype html><html><head><title>x</title></head><body><header>h</header></body></html>";
    let out = guarded(doc);
    assert!(out.starts_with("<!doctype html><html><head><meta id=\"lf-csp\""), "{out}");
    assert!(out.contains(CSP));
    // `<header>` is never taken for the head.
    let out = guarded("<!DOCTYPE html><body><header>h</header></body>");
    assert!(out.starts_with("<!DOCTYPE html><meta id=\"lf-csp\""), "{out}");
    let out = guarded("<p>bare</p>");
    assert!(out.starts_with("<meta id=\"lf-csp\""));
    let out = guarded("<html><HEAD lang=en><style>p{}</style></HEAD></html>");
    assert!(out.starts_with("<html><HEAD lang=en><meta id=\"lf-csp\""), "{out}");
}

#[test]
fn the_policy_lets_nothing_load() {
    assert!(CSP.starts_with("default-src 'none'"));
    assert!(!CSP.contains("http") && !CSP.contains('*') && !CSP.contains("script-src"));
}

#[test]
fn an_svg_holds_the_document_at_its_size() {
    let out = svg("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body>Hi</body></html>", 320.2, 640.0);
    assert!(out.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"321\" height=\"640\" viewBox=\"0 0 321 640\">"));
    assert!(out.contains("<rect width=\"321\" height=\"640\" fill=\"#FBF8F3\"/><foreignObject x=\"0\" y=\"0\" width=\"321\" height=\"640\"><html"), "{out}");
    assert!(out.ends_with("</foreignObject></svg>"));
}

#[test]
fn sizes_parse_and_too_big_pictures_are_refused() {
    assert_eq!(parse_size("648,3171"), Some((648.0, 3171.0)));
    assert_eq!(parse_size("NaN,3"), None);
    assert_eq!(parse_size("0,3"), None);
    assert_eq!(parse_size("garbage"), None);
    let three = Scale::new(3).unwrap();
    assert_eq!(too_big(1440.0, 3000.0, Format::Png, three), None);
    assert_eq!(too_big(1000.0, 10_600.0, Format::Png, three), None, "3000 × 31800 was drawn whole");
    assert!(too_big(6000.0, 6000.0, Format::Png, Scale::new(2).unwrap()).is_some(), "12000 × 12000 came out blank");
    let why = too_big(1440.0, 12000.0, Format::Png, three).unwrap();
    assert!(why.contains("PNG at 3x") && why.contains("PDF"), "{why}");
    // PDF and SVG have no pixels to run out of.
    assert_eq!(too_big(1440.0, 12000.0, Format::Pdf, three), None);
}

#[test]
fn html_is_never_drawn() {
    assert!(Job::start("<p>x</p>", Format::Html, Scale::default()).is_err());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn off_macos_drawing_says_why() {
    assert_eq!(Job::start("<p>x</p>", Format::Png, Scale::default()).err().as_deref(), Some(UNSUPPORTED));
}
