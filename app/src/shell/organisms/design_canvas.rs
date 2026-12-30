//! Design canvas (prototype): one wry web view showing an editor page with the versions of a
//! design side by side. A web view is a native child view drawn above GPUI, so the canvas and
//! everything floating over it (selection, toolbar, prompt box, Properties card) live in the
//! editor page; GPUI only places the view and hides it under menus and dialogs, as Browser
//! tabs do.
//!
//! The editor page and the version documents come from one custom protocol, so they share an
//! origin: the editor reads each version's DOM to hit-test and edit it. Versions render in
//! iframes sandboxed without `allow-scripts` and are served with a CSP that allows only inline
//! styles and this origin's images and fonts. Nothing here touches the network.
//!
//! The editor page reports selection, prompts and edits through wry's IPC as typed JSON;
//! [`parse_message`] checks each one against the layers the documents actually have.
//!
//! Fixture documents stand in for a design's files until the design data model lands.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{App, Bounds, Context, FocusHandle, Focusable, Pixels, Window, canvas, div, prelude::*};
use serde::Deserialize;
use wry::http::{Request, Response, StatusCode, header};

use crate::tokens::theme::ActiveTheme;

const SCHEME: &str = "loomfox-design";
/// The largest IPC message the editor page may send.
const MAX_MESSAGE: usize = 16 * 1024;
/// The longest prompt or comment.
const MAX_TEXT: usize = 4000;
/// The design pages shown (one for now), whose views are remembered.
const PAGES: [&str; 1] = ["booking"];
const MIN_ZOOM: f64 = 0.1;
const MAX_ZOOM: f64 = 8.0;
/// How far a view may be panned, in screen pixels.
const MAX_PAN: f64 = 1_000_000.0;

thread_local! {
    /// Each design page's last view (pan and zoom), for this run: a canvas opened again starts there.
    static VIEWS: RefCell<HashMap<String, View>> = RefCell::new(HashMap::new());
}

/// Where a design page's canvas is panned and zoomed: screen = board × zoom + (x, y).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

/// The views remembered so far, as the script that hands them to the editor page.
fn views_script() -> String {
    let views = VIEWS.with_borrow(|views| serde_json::to_string(views).unwrap_or_else(|_| "{}".into()));
    format!("window.__lfViews = {views};")
}

const EDITOR_HTML: &str = include_str!("design_canvas/editor.html");
const EDITOR_CSS: &str = include_str!("design_canvas/editor.css");
const EDITOR_JS: &str = include_str!("design_canvas/editor.js");
const BASE_CSS: &str = include_str!("design_canvas/fixtures/base.css");
const MARK_SVG: &str = include_str!("design_canvas/fixtures/mark.svg");
/// The versions shown, by frame id: Original, then the bot's A and B.
const FIXTURES: [(&str, &str); 3] = [
    ("original", include_str!("design_canvas/fixtures/original.html")),
    ("a", include_str!("design_canvas/fixtures/a.html")),
    ("b", include_str!("design_canvas/fixtures/b.html")),
];
const FONTS: [(&str, &[u8]); 3] = [
    ("Inter-400.ttf", include_bytes!("../../../assets/fonts/Inter-400.ttf")),
    ("Inter-500.ttf", include_bytes!("../../../assets/fonts/Inter-500.ttf")),
    ("Inter-600.ttf", include_bytes!("../../../assets/fonts/Inter-600.ttf")),
];

/// The editor page may run its own script and load this origin's styles, fonts, images and
/// frames; nothing else, and nothing from the network.
const EDITOR_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
     img-src 'self' data:; frame-src 'self'; connect-src 'none'; base-uri 'none'; form-action 'none'";
/// A version document: inline styles and this origin's images and fonts only. `sandbox` keeps
/// scripts off even if the document were opened outside its iframe.
const DOCUMENT_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; \
     font-src 'self'; base-uri 'none'; form-action 'none'; sandbox allow-same-origin";

/// Every design document is served as UTF-8 HTML whatever it declares: the transport's charset
/// wins over a `<meta charset>` in the document, so the viewer doesn't depend on what it says.
const DOCUMENT_TYPE: &str = "text/html; charset=utf-8";

/// Where the editor page is. WebView2 (and Android) serve a custom scheme as
/// `http://<scheme>.<host>`; WebKit keeps `<scheme>://<host>`.
fn origin() -> String {
    if cfg!(any(target_os = "windows", target_os = "android")) {
        format!("http://{SCHEME}.localhost")
    } else {
        format!("{SCHEME}://localhost")
    }
}

fn editor_url() -> String {
    format!("{}/editor.html", origin())
}

/// Whether the web view may go to `url`: this origin only (the editor and its frames).
fn may_load(url: &str) -> bool {
    let origin = origin();
    url == "about:blank" || url.strip_prefix(&origin).is_some_and(|rest| rest.starts_with('/'))
}

/// One fixture document as served: the shared styles put in.
fn document(frame: &str) -> Option<String> {
    FIXTURES.iter().find(|(id, _)| *id == frame).map(|(_, html)| html.replace("/*BASE*/", BASE_CSS))
}

/// A design document's response: UTF-8 HTML under the documents' policy, whatever it declares.
fn document_response(html: String) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, DOCUMENT_TYPE)
        .header("Content-Security-Policy", DOCUMENT_CSP)
        .header("X-Content-Type-Options", "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Cow::Owned(html.into_bytes()))
        .unwrap_or_else(|_| not_found())
}

/// Answers the custom protocol: the editor page, its assets, the version documents and their
/// images. Anything else is a 404.
fn serve(path: &str) -> Response<Cow<'static, [u8]>> {
    let respond = |kind: &str, csp: Option<&str>, body: Cow<'static, [u8]>| {
        let mut response = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, kind)
            .header("X-Content-Type-Options", "nosniff")
            .header(header::CACHE_CONTROL, "no-store");
        if let Some(csp) = csp {
            response = response.header("Content-Security-Policy", csp);
        }
        response.body(body).unwrap_or_else(|_| not_found())
    };
    match path {
        "/editor.html" => respond("text/html; charset=utf-8", Some(EDITOR_CSP), Cow::Borrowed(EDITOR_HTML.as_bytes())),
        "/editor.css" => respond("text/css; charset=utf-8", None, Cow::Borrowed(EDITOR_CSS.as_bytes())),
        "/editor.js" => respond("text/javascript; charset=utf-8", None, Cow::Borrowed(EDITOR_JS.as_bytes())),
        "/doc/img/mark.svg" => respond("image/svg+xml", Some(DOCUMENT_CSP), Cow::Borrowed(MARK_SVG.as_bytes())),
        _ => {
            if let Some(name) = path.strip_prefix("/fonts/")
                && let Some((_, bytes)) = FONTS.iter().find(|(file, _)| *file == name)
            {
                return respond("font/ttf", None, Cow::Borrowed(bytes));
            }
            if let Some(frame) = path.strip_prefix("/doc/").and_then(|file| file.strip_suffix(".html"))
                && let Some(html) = document(frame)
            {
                return document_response(html);
            }
            not_found()
        },
    }
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    let mut response = Response::new(Cow::Borrowed(&b""[..]));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// The `data-lf-id` values in `html`, the layers a user can select.
pub fn layer_ids(html: &str) -> HashSet<String> {
    const ATTR: &str = "data-lf-id=\"";
    let mut ids = HashSet::new();
    let mut rest = html;
    while let Some(at) = rest.find(ATTR) {
        rest = &rest[at + ATTR.len()..];
        let Some(end) = rest.find('"') else { break };
        ids.insert(rest[..end].to_string());
        rest = &rest[end..];
    }
    ids
}

/// The layers of each frame on the canvas, which messages may name.
pub struct Known {
    frames: HashMap<String, HashSet<String>>,
}

impl Known {
    pub fn fixtures() -> Self {
        Self { frames: FIXTURES.iter().map(|(id, html)| (id.to_string(), layer_ids(html))).collect() }
    }

    fn layer(&self, frame: &str, layer: &str) -> Result<(), Rejected> {
        let layers = self.frames.get(frame).ok_or(Rejected::UnknownFrame)?;
        if layers.contains(layer) { Ok(()) } else { Err(Rejected::UnknownLayer) }
    }
}

/// A property the editor may change on a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Property {
    Width,
    Height,
    Fill,
    Color,
    FontSize,
    FontWeight,
    FontStyle,
    TextDecoration,
    TextAlign,
    Opacity,
    Radius,
    Gap,
    Padding,
    Link,
    Locked,
}

impl Property {
    /// Whether `value` is one this property may take.
    fn allows(self, value: &str) -> bool {
        let number = |lo: f64, hi: f64| {
            value.len() <= 8
                && value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                && value.parse::<f64>().is_ok_and(|n| n.is_finite() && (lo..=hi).contains(&n))
        };
        match self {
            Self::Width | Self::Height => number(1.0, 4000.0),
            Self::FontSize => number(6.0, 200.0),
            Self::Opacity => number(0.0, 1.0),
            Self::Radius | Self::Gap | Self::Padding => number(0.0, 999.0),
            Self::Fill | Self::Color => {
                value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
            },
            Self::FontWeight => matches!(value, "400" | "500" | "600" | "700"),
            Self::FontStyle => matches!(value, "normal" | "italic"),
            Self::TextDecoration => matches!(value, "none" | "underline"),
            Self::TextAlign => matches!(value, "left" | "center" | "right"),
            Self::Locked => matches!(value, "true" | "false"),
            Self::Link => {
                value.is_empty()
                    || (value.len() <= 2000
                        && url::Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https")))
            },
        }
    }
}

/// How a frame looked once loaded.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameReport {
    pub frame: String,
    /// A script in the document ran: the sandbox failed.
    pub scripts_ran: bool,
    pub width: u32,
    pub height: u32,
}

/// What the editor page tells the app.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesignMessage {
    /// Every frame loaded.
    Ready { frames: Vec<FrameReport> },
    Select { frame: String, layer: String },
    Deselect,
    /// Words for the bot about the selected layer.
    Prompt { frame: String, layer: String, text: String },
    /// A comment on the selected layer.
    Comment { frame: String, layer: String, text: String },
    Edit { frame: String, layer: String, property: Property, value: String },
    /// The Properties card opened or closed.
    Properties { open: bool },
    /// The canvas was panned or zoomed.
    View { page: String, x: f64, y: f64, zoom: f64 },
}

/// Why a message from the editor page was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// Not from the editor page.
    Origin,
    TooLarge,
    /// Not JSON, an unknown kind, a missing or extra field.
    Malformed(String),
    UnknownFrame,
    UnknownLayer,
    BadValue,
    BadText,
    UnknownPage,
    BadView,
}

/// Checks one IPC message: from the editor page, small, well-formed, naming only frames and
/// layers that exist, with values each property allows.
pub fn parse_message(from: &str, body: &str, known: &Known) -> Result<DesignMessage, Rejected> {
    if from.split(['?', '#']).next() != Some(editor_url().as_str()) {
        return Err(Rejected::Origin);
    }
    if body.len() > MAX_MESSAGE {
        return Err(Rejected::TooLarge);
    }
    let message: DesignMessage = serde_json::from_str(body).map_err(|error| Rejected::Malformed(error.to_string()))?;
    let text_ok = |text: &str| !text.trim().is_empty() && text.chars().count() <= MAX_TEXT;
    match &message {
        DesignMessage::Ready { frames } => {
            if frames.len() != known.frames.len() || frames.iter().any(|report| !known.frames.contains_key(&report.frame)) {
                return Err(Rejected::UnknownFrame);
            }
        },
        DesignMessage::Select { frame, layer } => known.layer(frame, layer)?,
        DesignMessage::Prompt { frame, layer, text } | DesignMessage::Comment { frame, layer, text } => {
            known.layer(frame, layer)?;
            if !text_ok(text) {
                return Err(Rejected::BadText);
            }
        },
        DesignMessage::Edit { frame, layer, property, value } => {
            known.layer(frame, layer)?;
            if !property.allows(value) {
                return Err(Rejected::BadValue);
            }
        },
        DesignMessage::View { page, x, y, zoom } => {
            if !PAGES.contains(&page.as_str()) {
                return Err(Rejected::UnknownPage);
            }
            let pan_ok = |v: &f64| v.is_finite() && v.abs() <= MAX_PAN;
            if !pan_ok(x) || !pan_ok(y) || !zoom.is_finite() || !(MIN_ZOOM..=MAX_ZOOM).contains(zoom) {
                return Err(Rejected::BadView);
            }
        },
        DesignMessage::Deselect | DesignMessage::Properties { .. } => {},
    }
    Ok(message)
}

/// A design canvas tab: the editor page in a web view over the tab's area.
pub struct DesignCanvasView {
    webview: Rc<RefCell<Option<wry::WebView>>>,
    /// Set by the shell while a menu or dialog is open.
    suppressed: Rc<Cell<bool>>,
    /// Why the web view couldn't be embedded, if it couldn't.
    error: Rc<RefCell<Option<String>>>,
    /// Messages the editor page sent that passed [`parse_message`], oldest first.
    messages: Rc<RefCell<Vec<DesignMessage>>>,
    focus: FocusHandle,
}

impl DesignCanvasView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            webview: Rc::default(),
            suppressed: Rc::default(),
            error: Rc::default(),
            messages: Rc::default(),
            focus: cx.focus_handle(),
        }
    }

    pub fn title(&self) -> String {
        "Design".into()
    }

    /// Hides the native view. The tab's canvas shows it again when it next paints.
    pub fn hide(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.set_visible(false);
        }
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        self.suppressed.set(suppressed);
        if suppressed {
            self.hide();
        }
    }

    /// Runs `js` in the editor page; its result is printed (dev checks only).
    pub fn eval(&self, js: &str) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.evaluate_script_with_callback(js, |result| eprintln!("loomfox: design eval -> {result}"));
        }
    }

    #[allow(dead_code)]
    pub fn messages(&self) -> Vec<DesignMessage> {
        self.messages.borrow().clone()
    }

    fn place(
        bounds: Bounds<Pixels>,
        slot: &Rc<RefCell<Option<wry::WebView>>>,
        error: &Rc<RefCell<Option<String>>>,
        messages: &Rc<RefCell<Vec<DesignMessage>>>,
        window: &mut Window,
    ) {
        let rect = wry::Rect {
            position: wry::dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
            size: wry::dpi::LogicalSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)).into(),
        };
        if let Some(webview) = slot.borrow().as_ref() {
            let _ = webview.set_bounds(rect);
            let _ = webview.set_visible(true);
            return;
        }
        if error.borrow().is_some() {
            return;
        }
        let known = Known::fixtures();
        let inbox = messages.clone();
        let built = wry::WebViewBuilder::new()
            .with_url(editor_url())
            .with_bounds(rect)
            .with_background_color((14, 14, 16, 255))
            .with_initialization_script(views_script())
            .with_custom_protocol(SCHEME.into(), |_, request: Request<Vec<u8>>| serve(request.uri().path()))
            .with_navigation_handler(|url| {
                let allowed = may_load(&url);
                if !allowed {
                    eprintln!("loomfox: design canvas kept from loading {url}");
                }
                allowed
            })
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_ipc_handler(move |request: Request<String>| {
                let from = request.uri().to_string();
                match parse_message(&from, request.body(), &known) {
                    Ok(message) => {
                        eprintln!("loomfox: design {message:?}");
                        if let DesignMessage::View { page, x, y, zoom } = &message {
                            VIEWS.with_borrow_mut(|views| views.insert(page.clone(), View { x: *x, y: *y, zoom: *zoom }));
                        }
                        inbox.borrow_mut().push(message);
                    },
                    Err(why) => eprintln!("loomfox: design message refused ({why:?})"),
                }
            })
            .build_as_child(window);
        match built {
            Ok(webview) => *slot.borrow_mut() = Some(webview),
            Err(failure) => *error.borrow_mut() = Some(format!("Couldn't show the design: {failure}")),
        }
    }
}

impl Drop for DesignCanvasView {
    fn drop(&mut self) {
        self.hide();
    }
}

impl Focusable for DesignCanvasView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DesignCanvasView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let slot = self.webview.clone();
        let error = self.error.clone();
        let messages = self.messages.clone();
        let suppressed = self.suppressed.clone();
        let failure = self.error.borrow().clone();
        div()
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .relative()
            .bg(gpui::rgb(0x0E0E10))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if suppressed.get() {
                            if let Some(webview) = slot.borrow().as_ref() {
                                let _ = webview.set_visible(false);
                            }
                            return;
                        }
                        Self::place(bounds, &slot, &error, &messages, window);
                    },
                )
                .size_full(),
            )
            .when_some(failure, |this, failure| {
                this.child(div().absolute().inset_0().p_8().text_sm().text_color(theme.muted_foreground).child(failure))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> String {
        editor_url()
    }

    fn parse(body: &str) -> Result<DesignMessage, Rejected> {
        parse_message(&editor(), body, &Known::fixtures())
    }

    #[test]
    fn reads_the_layers_a_document_has() {
        let ids = layer_ids(r#"<main data-lf-id="page"><p data-lf-id="lede">x</p><div data-lf-idx="no"></div></main>"#);
        assert_eq!(ids, HashSet::from(["page".to_string(), "lede".to_string()]));
        let a = &Known::fixtures().frames["a"];
        assert!(a.contains("book") && a.contains("actions"));
        assert!(!a.contains("next"), "B's button isn't in A");
    }

    #[test]
    fn accepts_what_the_editor_sends() {
        assert_eq!(
            parse(r#"{"kind":"select","frame":"a","layer":"book"}"#),
            Ok(DesignMessage::Select { frame: "a".into(), layer: "book".into() })
        );
        assert_eq!(parse(r#"{"kind":"deselect"}"#), Ok(DesignMessage::Deselect));
        assert!(parse(r#"{"kind":"prompt","frame":"a","layer":"book","text":"Make it calmer"}"#).is_ok());
        assert!(parse(r#"{"kind":"comment","frame":"b","layer":"next","text":"이게 더 좋아요"}"#).is_ok());
        assert!(parse(r##"{"kind":"edit","frame":"a","layer":"book","property":"fill","value":"#2563eb"}"##).is_ok());
        assert!(parse(r#"{"kind":"edit","frame":"original","layer":"title","property":"width","value":"280"}"#).is_ok());
        assert!(parse(r#"{"kind":"properties","open":true}"#).is_ok());
        let ready = r#"{"kind":"ready","frames":[
            {"frame":"original","scripts_ran":false,"width":360,"height":600},
            {"frame":"a","scripts_ran":false,"width":360,"height":500},
            {"frame":"b","scripts_ran":false,"width":360,"height":400}]}"#;
        assert!(parse(ready).is_ok());
    }

    #[test]
    fn refuses_unknown_kinds_ids_and_fields() {
        assert!(matches!(parse(r#"{"kind":"delete","frame":"a","layer":"book"}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(parse(r#"{"kind":"select","frame":"a","layer":"book","extra":1}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(parse(r#"{"kind":"select","frame":"a"}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(parse("not json"), Err(Rejected::Malformed(_))));
        assert_eq!(parse(r#"{"kind":"select","frame":"c","layer":"book"}"#), Err(Rejected::UnknownFrame));
        assert_eq!(parse(r#"{"kind":"select","frame":"a","layer":"next"}"#), Err(Rejected::UnknownLayer));
        assert_eq!(parse(r#"{"kind":"ready","frames":[]}"#), Err(Rejected::UnknownFrame));
    }

    #[test]
    fn refuses_values_a_property_cant_take() {
        let edit = |property: &str, value: &str| {
            parse(&serde_json::json!({"kind": "edit", "frame": "a", "layer": "book", "property": property, "value": value}).to_string())
        };
        for (property, value) in [
            ("width", "0"),
            ("width", "5000"),
            ("width", "-3"),
            ("width", "1e3"),
            ("width", "NaN"),
            ("fill", "red"),
            ("fill", "#12345"),
            ("fill", "url(x)"),
            ("font_weight", "900"),
            ("opacity", "2"),
            ("link", "javascript:alert(1)"),
            ("link", "file:///etc/passwd"),
            ("locked", "yes"),
        ] {
            assert_eq!(edit(property, value), Err(Rejected::BadValue), "{property} = {value}");
        }
        assert!(matches!(edit("position", "absolute"), Err(Rejected::Malformed(_))));
        assert!(edit("link", "https://example.com/booking").is_ok());
        assert!(edit("link", "").is_ok());
    }

    #[test]
    fn refuses_empty_or_long_text_and_other_senders() {
        assert_eq!(parse(r#"{"kind":"prompt","frame":"a","layer":"book","text":"  "}"#), Err(Rejected::BadText));
        let long = serde_json::json!({"kind": "prompt", "frame": "a", "layer": "book", "text": "x".repeat(MAX_TEXT + 1)});
        assert_eq!(parse(&long.to_string()), Err(Rejected::BadText));
        let huge = serde_json::json!({"kind": "prompt", "frame": "a", "layer": "book", "text": "x".repeat(MAX_MESSAGE)});
        assert_eq!(parse(&huge.to_string()), Err(Rejected::TooLarge));
        let from_frame = format!("{}/doc/a.html", origin());
        assert_eq!(parse_message(&from_frame, r#"{"kind":"deselect"}"#, &Known::fixtures()), Err(Rejected::Origin));
        assert_eq!(parse_message("https://example.com/editor.html", r#"{"kind":"deselect"}"#, &Known::fixtures()), Err(Rejected::Origin));
    }

    #[test]
    fn checks_views_and_remembers_them_per_page() {
        assert!(parse(r#"{"kind":"view","page":"booking","x":-120.5,"y":40,"zoom":3}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"view","page":"other","x":0,"y":0,"zoom":1}"#), Err(Rejected::UnknownPage));
        for bad in [r#""x":0,"y":0,"zoom":0.05"#, r#""x":0,"y":0,"zoom":9"#, r#""x":2e6,"y":0,"zoom":1"#] {
            assert_eq!(parse(&format!(r#"{{"kind":"view","page":"booking",{bad}}}"#)), Err(Rejected::BadView), "{bad}");
        }
        assert!(matches!(parse(r#"{"kind":"view","page":"booking","x":"NaN","y":0,"zoom":1}"#), Err(Rejected::Malformed(_))));
        VIEWS.with_borrow_mut(|views| views.insert("booking".into(), View { x: 10.0, y: 20.0, zoom: 2.5 }));
        assert_eq!(views_script(), r#"window.__lfViews = {"booking":{"x":10.0,"y":20.0,"zoom":2.5}};"#);
    }

    #[test]
    fn serves_only_its_own_files_with_a_strict_policy() {
        let page = serve("/editor.html");
        assert_eq!(page.status(), StatusCode::OK);
        assert!(page.headers()["Content-Security-Policy"].to_str().unwrap().contains("default-src 'none'"));
        let doc = serve("/doc/b.html");
        assert_eq!(doc.status(), StatusCode::OK);
        let csp = doc.headers()["Content-Security-Policy"].to_str().unwrap();
        assert!(csp.contains("default-src 'none'") && csp.contains("sandbox") && !csp.contains("script-src"));
        assert!(String::from_utf8_lossy(doc.body()).contains("@font-face"), "the shared styles are put in");
        assert_eq!(serve("/fonts/Inter-400.ttf").status(), StatusCode::OK);
        for missing in ["/", "/doc/c.html", "/doc/../editor.html", "/fonts/JetBrainsMono-400.ttf", "/etc/passwd"] {
            assert_eq!(serve(missing).status(), StatusCode::NOT_FOUND, "{missing}");
        }
    }

    #[test]
    fn serves_every_document_as_utf8_whatever_it_declares() {
        for frame in ["original", "a", "b"] {
            let doc = serve(&format!("/doc/{frame}.html"));
            assert_eq!(doc.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8", "{frame}");
        }
        let latin = r#"<!doctype html><meta charset="windows-1252"><meta http-equiv="Content-Type" content="text/html; charset=iso-8859-1"><p>café</p>"#;
        let doc = document_response(latin.to_string());
        assert_eq!(doc.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(doc.headers()["X-Content-Type-Options"], "nosniff");
        assert_eq!(doc.body().as_ref(), latin.as_bytes(), "the bytes are served as they are");
    }

    #[test]
    fn the_web_view_stays_on_its_own_origin() {
        assert!(may_load(&editor_url()));
        assert!(may_load(&format!("{}/doc/a.html", origin())));
        assert!(may_load("about:blank"));
        for refused in ["https://example.com/", "file:///etc/passwd", "loomfox-design://evil.com/", "loomfox-design://localhost.evil.com/x"] {
            assert!(!may_load(refused), "{refused}");
        }
    }
}
