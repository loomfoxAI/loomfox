//! The design canvas: one wry web view showing an editor page with the versions of one page of
//! a design side by side. A web view is a native child view drawn above GPUI, so the canvas and
//! everything floating over it (selection, toolbars, the prompt, the Properties card) live in
//! the editor page; GPUI only places the view and hides it under menus and dialogs, as it does
//! a Browser tab.
//!
//! The editor page and the version documents come from one custom protocol, so they share an
//! origin: the editor reads each version's DOM to hit-test and edit it. Versions render in
//! iframes sandboxed without `allow-scripts`, cleaned again as they are read
//! ([`loomfox_core::design::read_html`]) and served with a policy that allows only inline styles
//! and the version's own images and fonts. Nothing here touches the network, and the view never
//! leaves its own origin.
//!
//! What the canvas shows is a [`Scene`] the page hands it; the editor page reports selection,
//! prompts, comments and edits through wry's IPC as typed JSON, and [`parse_message`] checks each
//! against the scene before the page hears of it ([`CanvasEvent`]).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{App, Context, EventEmitter, FocusHandle, Focusable, Task, Window, canvas, div, prelude::*};
use loomfox_core::design::add::{NewLayer, Shape};
use loomfox_core::design::edit::Change;
use loomfox_core::design::html::ColourToken;
use serde::{Deserialize, Serialize};
use wry::http::{Request, Response, StatusCode, header};

const SCHEME: &str = "loomfox-design";
/// The largest IPC message the editor page may send.
const MAX_MESSAGE: usize = 16 * 1024;
/// The longest prompt or comment.
const MAX_TEXT: usize = 4000;
const MIN_ZOOM: f64 = 0.1;
const MAX_ZOOM: f64 = 8.0;
/// How far a view may be panned, in screen pixels.
const MAX_PAN: f64 = 1_000_000.0;
/// The most one served file may weigh.
const ASSET_MAX: u64 = 20 * 1024 * 1024;

thread_local! {
    /// Each design page's last view (pan and zoom), for this run: a canvas showing it again
    /// starts there.
    static VIEWS: RefCell<HashMap<String, View>> = RefCell::new(HashMap::new());
}

/// Where a page's canvas is panned and zoomed: screen = board × zoom + (x, y).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

const EDITOR_HTML: &str = include_str!("design_canvas/editor.html");
const EDITOR_CSS: &str = include_str!("design_canvas/editor.css");
const EDITOR_JS: &str = include_str!("design_canvas/editor.js");
const COMPARE_JS: &str = include_str!("design_canvas/compare.js");
const COMPARE_CSS: &str = include_str!("design_canvas/compare.css");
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
/// What an image or a font of a version may do: nothing (an SVG can hold scripts).
const ASSET_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// How a version on the canvas stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameState {
    Ready,
    Drawing,
    /// Left drawing: its bot won't finish it.
    Stopped,
    Failed,
    /// Still to come from an ask.
    Waiting,
    /// The blank frame of a page with no versions yet, named after the page.
    Empty,
}

/// A word after a frame's name: Picked, Built, Drawing…
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub text: String,
    /// `orange`, `blue` or `cream`.
    pub tone: &'static str,
}

/// One version on the canvas, as the editor page draws it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Frame {
    /// The version's id (`original`, `a`…); `waiting-N` for one still to come.
    pub id: String,
    /// "A · Calmer, two columns".
    pub name: String,
    /// "A", for the Properties path.
    pub short: String,
    /// Who drew it.
    pub who: Option<String>,
    /// Said when hovering the name: that Loomfox can't confirm who drew it.
    pub who_tip: Option<String>,
    /// Their picture, as an address on the canvas (`/face/N`).
    pub face: Option<String>,
    pub tag: Option<Tag>,
    pub state: FrameState,
    /// Why it stopped or failed.
    pub note: Option<String>,
    /// Its document's address on the canvas; changes when the document does.
    pub src: Option<String>,
    /// The bot its prompt asks unless you choose another: one of the scene's `bots`, by id.
    pub bot: Option<String>,
    /// Why it can't be changed by hand, when it can't (it is picked).
    pub refusal: Option<String>,
    /// The colours its document names, so Properties can say "Green 600" for `#2f7d6d`.
    pub tokens: Vec<ColourToken>,
}

/// The version an ask about a layer brought, to select once it shows (once per ask).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SelectNew {
    /// The ask's id.
    pub ask: String,
    pub version: String,
    /// The layer the words were about, selected when the new version has it.
    pub layer: String,
}

/// A bot the prompt may ask.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Bot {
    pub id: String,
    pub name: String,
    /// Their picture, as an address on the canvas (`/face/N`).
    pub face: Option<String>,
}

/// A font a layer may be set in: its name and the CSS that sets it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Font {
    pub name: String,
    pub value: String,
}

/// What the canvas shows: one page of a design.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Scene {
    /// `design/page`: messages about anything else are refused.
    pub key: String,
    /// The design's name, for the Properties path.
    pub design: String,
    pub frames: Vec<Frame>,
    /// The bots a prompt may go to: hired and working.
    pub bots: Vec<Bot>,
    /// A version to select once it shows: the one drawn for words you sent about a layer.
    pub select: Option<SelectNew>,
    /// The words the editor page uses, in the app's language.
    pub copy: HashMap<&'static str, String>,
    pub fonts: Vec<Font>,
    pub shadows: Vec<String>,
    /// Two of the page's versions side by side, when comparing.
    pub compare: Option<CompareScene>,
}

/// Compare: two ready versions side by side, moving together, each yours to change or use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CompareScene {
    pub left: String,
    pub right: String,
    /// Every ready version either side may show, in the page's order.
    pub choices: Vec<CompareChoice>,
    /// The line at the bottom, and its button that ends Compare.
    pub hint: String,
    pub done: String,
    /// Said over a side's name: that it opens the list of versions.
    pub choose: String,
}

/// A version Compare may show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CompareChoice {
    pub id: String,
    pub name: String,
    /// Picked, Built…
    pub tag: Option<Tag>,
    /// Its Use button's words, when it can be used ("Use A", "Make the task").
    pub use_label: Option<String>,
}

/// What may be read for a scene: its versions' folders and the pictures of who drew them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources {
    /// The page id in the scene's addresses.
    pub page: String,
    /// Each ready version's folder, by version id.
    pub versions: HashMap<String, PathBuf>,
    /// Pictures, by their number in `/face/N`.
    pub faces: Vec<PathBuf>,
    /// The layers of each ready version, by version id: what messages may name.
    pub layers: HashMap<String, HashSet<String>>,
}

/// What a message names, checked against the scene showing.
#[derive(Clone, Debug, Default)]
struct Known {
    key: String,
    layers: HashMap<String, HashSet<String>>,
    bots: HashSet<String>,
}

impl Known {
    fn layer(&self, scene: &str, frame: &str, layer: &str) -> Result<(), Rejected> {
        if scene != self.key {
            return Err(Rejected::Stale);
        }
        let layers = self.layers.get(frame).ok_or(Rejected::UnknownFrame)?;
        if layers.contains(layer) { Ok(()) } else { Err(Rejected::UnknownLayer) }
    }

    /// A ready version of the scene showing.
    fn frame(&self, scene: &str, frame: &str) -> Result<(), Rejected> {
        if scene != self.key {
            return Err(Rejected::Stale);
        }
        if self.layers.contains_key(frame) { Ok(()) } else { Err(Rejected::UnknownFrame) }
    }
}

/// Where the editor page is. WebView2 (and Android) serve a custom scheme as
/// `http://<scheme>.<host>`; WebKit keeps `<scheme>://<host>`.
fn origin() -> String {
    if cfg!(any(target_os = "windows", target_os = "android")) { format!("http://{SCHEME}.localhost") } else { format!("{SCHEME}://localhost") }
}

fn editor_url() -> String {
    format!("{}/editor.html", origin())
}

/// Whether the web view may go to `url`: this origin only (the editor and its frames).
fn may_load(url: &str) -> bool {
    let origin = origin();
    url == "about:blank" || url.strip_prefix(&origin).is_some_and(|rest| rest.starts_with('/'))
}

/// The address of version `version`'s document on page `page`, changing with `stamp`.
pub fn document_src(page: &str, version: &str, stamp: u128) -> String {
    format!("/doc/{page}/{version}/index.html?r={stamp}")
}

/// What a response is served as, by file kind. Images and fonts only.
fn asset_type(name: &str) -> Option<&'static str> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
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

/// A regular file under `dir` by the `/`-separated `rest`: no link anywhere on the way, no
/// hidden or climbing step, at most [`ASSET_MAX`].
fn plain_file(dir: &Path, rest: &str) -> Option<Vec<u8>> {
    let mut path = dir.to_path_buf();
    if !std::fs::symlink_metadata(&path).ok()?.is_dir() {
        return None;
    }
    let steps: Vec<&str> = rest.split('/').collect();
    if steps.is_empty() || steps.len() > 5 {
        return None;
    }
    for (n, step) in steps.iter().enumerate() {
        let step = percent_decode(step)?;
        if step.is_empty() || step.starts_with('.') || step.contains(['\\', '/', ':', '\0']) {
            return None;
        }
        path.push(&step);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        let last = n + 1 == steps.len();
        if (last && !meta.is_file()) || (!last && !meta.is_dir()) || meta.file_type().is_symlink() {
            return None;
        }
        if last && meta.len() > ASSET_MAX {
            return None;
        }
    }
    std::fs::read(&path).ok()
}

fn percent_decode(step: &str) -> Option<String> {
    let bytes = step.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn respond(kind: &str, csp: Option<&str>, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>> {
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, kind)
        .header("X-Content-Type-Options", "nosniff")
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(csp) = csp {
        response = response.header("Content-Security-Policy", csp);
    }
    response.body(body).unwrap_or_else(|_| not_found())
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    let mut response = Response::new(Cow::Borrowed(&b""[..]));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// Answers the custom protocol: the editor page and its files, the shown page's version
/// documents (cleaned as they are read) and their images and fonts, and the pictures of who drew
/// them. Anything else is a 404.
fn serve(path: &str, sources: &Sources) -> Response<Cow<'static, [u8]>> {
    match path {
        "/editor.html" => return respond("text/html; charset=utf-8", Some(EDITOR_CSP), Cow::Borrowed(EDITOR_HTML.as_bytes())),
        "/editor.css" => return respond("text/css; charset=utf-8", None, Cow::Borrowed(EDITOR_CSS.as_bytes())),
        "/editor.js" => return respond("text/javascript; charset=utf-8", None, Cow::Borrowed(EDITOR_JS.as_bytes())),
        "/compare.js" => return respond("text/javascript; charset=utf-8", None, Cow::Borrowed(COMPARE_JS.as_bytes())),
        "/compare.css" => return respond("text/css; charset=utf-8", None, Cow::Borrowed(COMPARE_CSS.as_bytes())),
        _ => {},
    }
    if let Some(name) = path.strip_prefix("/fonts/")
        && let Some((_, bytes)) = FONTS.iter().find(|(file, _)| *file == name)
    {
        return respond("font/ttf", None, Cow::Borrowed(bytes));
    }
    if let Some(n) = path.strip_prefix("/face/").and_then(|n| n.parse::<usize>().ok())
        && let Some(file) = sources.faces.get(n)
        && let Some(kind) = file.file_name().and_then(|name| name.to_str()).and_then(asset_type).filter(|kind| kind.starts_with("image/"))
        && let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|name| name.to_str()))
        && let Some(bytes) = plain_file(dir, name)
    {
        return respond(kind, Some(ASSET_CSP), Cow::Owned(bytes));
    }
    let Some(rest) = path.strip_prefix("/doc/") else { return not_found() };
    let mut parts = rest.splitn(3, '/');
    let (Some(page), Some(version), Some(file)) = (parts.next(), parts.next(), parts.next()) else { return not_found() };
    if page != sources.page {
        return not_found();
    }
    let Some(dir) = sources.versions.get(version) else { return not_found() };
    if file == "index.html" {
        let Some(text) = loomfox_core::design::read_document(&dir.join("index.html")) else { return not_found() };
        // Cleaned again here, whatever wrote it, and served as UTF-8 whatever it declares.
        let html = loomfox_core::design::html::clean(&text).html;
        return respond("text/html; charset=utf-8", Some(DOCUMENT_CSP), Cow::Owned(html.into_bytes()));
    }
    if let Some(asset) = file.strip_prefix("assets/")
        && let Some(kind) = asset_type(asset)
        && let Some(bytes) = plain_file(&dir.join("assets"), asset)
    {
        return respond(kind, Some(ASSET_CSP), Cow::Owned(bytes));
    }
    not_found()
}

/// A hand edit as the editor page sends it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum EditMessage {
    Style(Vec<(String, String)>),
    Link(Option<String>),
    Locked(bool),
    /// A layer drawn with the Frame, Text or Draw tool: only its id and numbers (and the
    /// text); the markup is written by the app.
    Add(AddMessage),
}

/// A drawn layer as the editor page sends it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddMessage {
    id: String,
    shape: ShapeMessage,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum ShapeMessage {
    Frame { x: f64, y: f64, width: f64, height: f64 },
    Text { x: f64, y: f64, text: String },
    Path { points: Vec<(f64, f64)> },
}

impl EditMessage {
    fn change(self) -> Change {
        match self {
            EditMessage::Style(set) => Change::Style(set),
            EditMessage::Link(link) => Change::Link(link),
            EditMessage::Locked(locked) => Change::Locked(locked),
            EditMessage::Add(AddMessage { id, shape }) => Change::Add(NewLayer {
                id,
                shape: match shape {
                    ShapeMessage::Frame { x, y, width, height } => Shape::Frame { x, y, width, height },
                    ShapeMessage::Text { x, y, text } => Shape::Text { x, y, text },
                    ShapeMessage::Path { points } => Shape::Path { points },
                },
            }),
        }
    }
}

/// What the editor page tells the app.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Message {
    /// The page loaded and wants its scene.
    Hello,
    Select { scene: String, frame: String, layer: String },
    Deselect { scene: String },
    /// Words for the bot about the selected layer (or the frame, when it is the frame's own).
    Prompt { scene: String, frame: String, layer: String, text: String, bot: String },
    /// A comment on the selected layer.
    Comment { scene: String, frame: String, layer: String, text: String },
    Edit { scene: String, frame: String, layer: String, change: EditMessage },
    /// The Properties card opened, or closed and slid out.
    Properties { open: bool },
    /// The canvas was panned or zoomed.
    View { scene: String, x: f64, y: f64, zoom: f64 },
    /// Compare shows these two versions.
    CompareSet { scene: String, left: String, right: String },
    /// Compare ends (Done or Esc).
    CompareEnd { scene: String },
    /// Use, pressed for a version Compare shows.
    CompareUse { scene: String, frame: String },
}

/// Why a message from the editor page was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// Not from the editor page.
    Origin,
    TooLarge,
    /// Not JSON, an unknown kind, a missing or extra field.
    Malformed(String),
    /// About a page no longer shown.
    Stale,
    UnknownFrame,
    UnknownLayer,
    /// A prompt for a bot the scene doesn't offer.
    UnknownBot,
    BadEdit,
    BadText,
    BadView,
    /// Compare with the same version on both sides.
    SameVersion,
}

/// Checks one IPC message: from the editor page, small, well formed, naming only the shown
/// page and layers its ready versions have, with edits a hand edit may make.
fn parse_message(from: &str, body: &str, known: &Known) -> Result<Message, Rejected> {
    if from.split(['?', '#']).next() != Some(editor_url().as_str()) {
        return Err(Rejected::Origin);
    }
    if body.len() > MAX_MESSAGE {
        return Err(Rejected::TooLarge);
    }
    let message: Message = serde_json::from_str(body).map_err(|error| Rejected::Malformed(error.to_string()))?;
    let text_ok = |text: &str| !text.trim().is_empty() && text.chars().count() <= MAX_TEXT;
    match &message {
        Message::Hello | Message::Properties { .. } => {},
        Message::Select { scene, frame, layer } => known.layer(scene, frame, layer)?,
        Message::Deselect { scene } => {
            if *scene != known.key {
                return Err(Rejected::Stale);
            }
        },
        Message::Prompt { scene, frame, layer, text, bot } => {
            known.layer(scene, frame, layer)?;
            if !text_ok(text) {
                return Err(Rejected::BadText);
            }
            if !known.bots.contains(bot) {
                return Err(Rejected::UnknownBot);
            }
        },
        Message::Comment { scene, frame, layer, text } => {
            known.layer(scene, frame, layer)?;
            if !text_ok(text) {
                return Err(Rejected::BadText);
            }
        },
        Message::Edit { scene, frame, layer, change } => {
            known.layer(scene, frame, layer)?;
            if !change.clone().change().valid() {
                return Err(Rejected::BadEdit);
            }
        },
        Message::CompareSet { scene, left, right } => {
            known.frame(scene, left)?;
            known.frame(scene, right)?;
            if left == right {
                return Err(Rejected::SameVersion);
            }
        },
        Message::CompareUse { scene, frame } => known.frame(scene, frame)?,
        Message::CompareEnd { scene } => {
            if *scene != known.key {
                return Err(Rejected::Stale);
            }
        },
        Message::View { scene, x, y, zoom } => {
            if *scene != known.key {
                return Err(Rejected::Stale);
            }
            let pan_ok = |v: &f64| v.is_finite() && v.abs() <= MAX_PAN;
            if !pan_ok(x) || !pan_ok(y) || !zoom.is_finite() || !(MIN_ZOOM..=MAX_ZOOM).contains(zoom) {
                return Err(Rejected::BadView);
            }
        },
    }
    Ok(message)
}

/// What happened on the canvas that the page acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum CanvasEvent {
    /// A layer of a version was selected (`root`: the version's own top layer), or none.
    Selected(Option<Selection>),
    /// Each names the scene it was made on (`design/page`), which the page checks is still
    /// the one shown before acting on it.
    Prompt { scene: String, version: String, layer: String, text: String, bot: String },
    Comment { scene: String, version: String, layer: String, text: String },
    Edit { scene: String, version: String, layer: String, change: Change },
    /// The Properties card wants the room on the right, or gave it back.
    Properties(bool),
    Compare(CompareEvent),
}

/// What was done in Compare, each naming the scene it was done on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompareEvent {
    Set { scene: String, left: String, right: String },
    End { scene: String },
    Use { scene: String, version: String },
}

impl CompareEvent {
    pub fn scene(&self) -> &str {
        match self {
            CompareEvent::Set { scene, .. } | CompareEvent::End { scene } | CompareEvent::Use { scene, .. } => scene,
        }
    }
}

/// A selected layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub version: String,
    pub layer: String,
}

/// The canvas: the editor page in a web view over the area it is drawn in.
pub struct DesignCanvas {
    webview: Rc<RefCell<Option<wry::WebView>>>,
    /// Set by the shell while the canvas isn't on screen, or a menu or dialog is over it.
    suppressed: Rc<Cell<bool>>,
    /// Let show again since it last drew: a cached Design tab draws afresh, so its paint places
    /// the web view again.
    redraw: Cell<bool>,
    /// Why the web view couldn't be embedded, if it couldn't.
    error: Rc<RefCell<Option<String>>>,
    /// Where the canvas was last drawn, and what GPUI draws over it this frame (toasts): the web
    /// view draws over everything, so it keeps out of their way ([`uncovered`]).
    area: Cell<Option<gpui::Bounds<gpui::Pixels>>>,
    covers: RefCell<Vec<gpui::Bounds<gpui::Pixels>>>,
    sources: Arc<Mutex<Sources>>,
    known: Rc<RefCell<Known>>,
    scene: Scene,
    /// The editor page asked for its scene since it last loaded.
    hello: Rc<Cell<bool>>,
    /// What was last handed to the editor page.
    pushed: RefCell<Option<String>>,
    inbox: async_channel::Sender<Message>,
    selection: Option<Selection>,
    focus: FocusHandle,
    _listen: Task<()>,
}

impl EventEmitter<CanvasEvent> for DesignCanvas {}

impl DesignCanvas {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (inbox, messages) = async_channel::unbounded::<Message>();
        let listen = cx.spawn(async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                if this.update(cx, |this, cx| this.receive(message, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            webview: Rc::default(),
            suppressed: Rc::new(Cell::new(true)),
            redraw: Cell::new(false),
            error: Rc::default(),
            area: Cell::new(None),
            covers: RefCell::default(),
            sources: Arc::default(),
            known: Rc::default(),
            scene: Scene::default(),
            hello: Rc::default(),
            pushed: RefCell::new(None),
            inbox,
            selection: None,
            focus: cx.focus_handle(),
            _listen: listen,
        }
    }

    #[cfg(test)]
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Shows `scene`, reading from `sources`. The editor page gets only what changed.
    pub fn set_scene(&mut self, scene: Scene, sources: Sources, cx: &mut Context<Self>) {
        if scene.key != self.scene.key && self.selection.take().is_some() {
            cx.emit(CanvasEvent::Selected(None));
        }
        // A selection whose layer is gone goes too.
        if let Some(selection) = &self.selection
            && !sources.layers.get(&selection.version).is_some_and(|layers| layers.contains(&selection.layer))
        {
            self.selection = None;
            cx.emit(CanvasEvent::Selected(None));
        }
        let bots = scene.bots.iter().map(|bot| bot.id.clone()).collect();
        *self.known.borrow_mut() = Known { key: scene.key.clone(), layers: sources.layers.clone(), bots };
        if let Ok(mut served) = self.sources.lock() {
            *served = sources;
        }
        self.scene = scene;
        self.push(false);
    }

    /// Hands the scene to the editor page, with the view it last had; only when it changed,
    /// unless `force`.
    fn push(&self, force: bool) {
        if !self.hello.get() {
            return;
        }
        let view = VIEWS.with_borrow(|views| views.get(&self.scene.key).copied());
        let payload = serde_json::json!({
            "key": self.scene.key,
            "design": self.scene.design,
            "frames": self.scene.frames,
            "copy": self.scene.copy,
            "fonts": self.scene.fonts,
            "shadows": self.scene.shadows,
            "compare": self.scene.compare,
            "view": view,
        });
        let Ok(json) = serde_json::to_string(&payload) else { return };
        if !force && self.pushed.borrow().as_deref() == Some(json.as_str()) {
            return;
        }
        // Handed over as a string the page parses, never as script.
        self.script(&format!("window.lf&&window.lf.scene(JSON.parse({}))", js_string(&json)));
        *self.pushed.borrow_mut() = Some(json);
    }

    /// An edit to `version` was saved: its document is now at `src`, which the page already shows.
    pub fn saved(&self, version: &str, src: &str) {
        self.script(&format!("window.lf&&window.lf.saved({},{})", js_string(version), js_string(src)));
    }

    /// An edit to `version` wasn't saved: says why, and shows the version as it is.
    pub fn refused(&self, version: &str, why: &str) {
        self.script(&format!("window.lf&&window.lf.refused({},{})", js_string(version), js_string(why)));
    }

    /// Selects `layer` of `version` from outside the canvas (the Layers list), as a click there
    /// would, and brings it into view. Only a layer of the scene shown: anything else (a list
    /// drawn for a scene since replaced, a layer gone) is dropped. Whether it was selected.
    pub fn select_layer(&mut self, scene: &str, version: &str, layer: &str, cx: &mut Context<Self>) -> bool {
        if self.known.borrow().layer(scene, version, layer).is_err() {
            return false;
        }
        let selection = Selection { version: version.to_string(), layer: layer.to_string() };
        if self.selection.as_ref() != Some(&selection) {
            self.selection = Some(selection.clone());
            cx.emit(CanvasEvent::Selected(Some(selection)));
        }
        self.script(&format!("window.lf&&window.lf.pick({},{},{})", js_string(scene), js_string(version), js_string(layer)));
        true
    }

    /// Locks or unlocks `layer` of `version` the way the canvas's Lock does: selected, then
    /// toggled there, so a picked version or a locked parent refuses it the same way.
    pub fn toggle_lock(&mut self, scene: &str, version: &str, layer: &str, cx: &mut Context<Self>) -> bool {
        if !self.select_layer(scene, version, layer, cx) {
            return false;
        }
        self.script(&format!("window.lf&&window.lf.lock({},{},{})", js_string(scene), js_string(version), js_string(layer)));
        true
    }

    /// Brings `version`'s frame into view, selecting its top layer `root` when it has one.
    /// Only a frame of the scene shown.
    pub fn reveal(&mut self, scene: &str, version: &str, root: Option<&str>, cx: &mut Context<Self>) -> bool {
        if scene != self.scene.key || !self.scene.frames.iter().any(|frame| frame.id == version) {
            return false;
        }
        if let Some(root) = root
            && self.select_layer(scene, version, root, cx)
        {
            return true;
        }
        self.script(&format!("window.lf&&window.lf.reveal({},{})", js_string(scene), js_string(version)));
        true
    }

    /// A short note at the bottom of the canvas.
    pub fn toast(&self, text: &str) {
        self.script(&format!("window.lf&&window.lf.toast({})", js_string(text)));
    }

    fn script(&self, js: &str) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.evaluate_script(js);
        }
    }

    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Hello => {
                self.hello.set(true);
                self.push(true);
            },
            Message::Select { frame, layer, .. } => {
                let selection = Selection { version: frame, layer };
                if self.selection.as_ref() != Some(&selection) {
                    self.selection = Some(selection.clone());
                    cx.emit(CanvasEvent::Selected(Some(selection)));
                }
            },
            Message::Deselect { .. } => {
                if self.selection.take().is_some() {
                    cx.emit(CanvasEvent::Selected(None));
                }
            },
            Message::Prompt { scene, frame, layer, text, bot } => cx.emit(CanvasEvent::Prompt { scene, version: frame, layer, text: text.trim().to_string(), bot }),
            Message::Comment { scene, frame, layer, text } => cx.emit(CanvasEvent::Comment { scene, version: frame, layer, text: text.trim().to_string() }),
            Message::Edit { scene, frame, layer, change } => cx.emit(CanvasEvent::Edit { scene, version: frame, layer, change: change.change() }),
            Message::Properties { open } => cx.emit(CanvasEvent::Properties(open)),
            Message::CompareSet { scene, left, right } => cx.emit(CanvasEvent::Compare(CompareEvent::Set { scene, left, right })),
            Message::CompareEnd { scene } => cx.emit(CanvasEvent::Compare(CompareEvent::End { scene })),
            Message::CompareUse { scene, frame } => cx.emit(CanvasEvent::Compare(CompareEvent::Use { scene, version: frame })),
            Message::View { scene, x, y, zoom } => {
                VIEWS.with_borrow_mut(|views| views.insert(scene, View { x, y, zoom }));
            },
        }
    }

    /// Gives the editor page the keyboard, so its keys (Esc) work at once.
    pub fn focus_view(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.focus();
        }
    }

    /// Hands the keyboard back to the app's own view: a click outside the canvas (a text box
    /// beside it) must type there, Korean too, not reach the canvas's single-key tools.
    pub fn release_keys(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.focus_parent();
        }
    }

    /// Hides the native view. The canvas shows it again when it next paints.
    pub fn hide(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.set_visible(false);
        }
    }

    /// Whether the shell keeps the canvas off screen.
    #[cfg(test)]
    pub fn suppressed(&self) -> bool {
        self.suppressed.get()
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        // Only the canvas's paint shows the web view again.
        let was = self.suppressed.replace(suppressed);
        if was && !suppressed {
            self.redraw.set(true);
        }
        if suppressed {
            self.hide();
            // Put away (a dialog, another page): a hidden canvas must not keep the keyboard.
            if !was {
                self.release_keys();
            }
        }
    }

    /// It was let show again since it last drew: a cached view holding it must draw afresh.
    pub fn stale(&self) -> bool {
        self.redraw.get()
    }

    /// A new frame: nothing covers the canvas until something drawn over it says so ([`cover`]).
    /// The web view takes its whole area back now, or at its next paint.
    ///
    /// [`cover`]: Self::cover
    pub fn begin_covers(&self) {
        if std::mem::take(&mut *self.covers.borrow_mut()).is_empty() {
            return;
        }
        self.fit();
    }

    /// `bounds`, drawn over the canvas this frame (a toast): the web view keeps out of it, at
    /// once, so a cached tab that doesn't paint again keeps out of it too.
    pub fn cover(&self, bounds: gpui::Bounds<gpui::Pixels>) {
        self.covers.borrow_mut().push(bounds);
        self.fit();
    }

    /// The part of the canvas the web view takes now ([`uncovered`]), None for none of it.
    pub fn showing(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        uncovered(self.area.get()?, &self.covers.borrow())
    }

    /// The web view placed again over its area, less what covers it.
    fn fit(&self) {
        if self.suppressed.get() || self.area.get().is_none() {
            return;
        }
        if let Some(webview) = self.webview.borrow().as_ref() {
            match self.showing() {
                Some(bounds) => {
                    let _ = webview.set_bounds(rect_of(bounds));
                    let _ = webview.set_visible(true);
                },
                None => {
                    let _ = webview.set_visible(false);
                },
            }
        }
    }

    fn place(&self, bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window) {
        self.area.set(Some(bounds));
        let Some(shown) = self.showing() else {
            self.hide();
            return;
        };
        let rect = rect_of(shown);
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.set_bounds(rect);
            let _ = webview.set_visible(true);
            return;
        }
        if self.error.borrow().is_some() || cfg!(any(test, feature = "screenshot")) {
            return;
        }
        let known = self.known.clone();
        let inbox = self.inbox.clone();
        let hello = self.hello.clone();
        let sources = self.sources.clone();
        let built = wry::WebViewBuilder::new()
            .with_url(editor_url())
            .with_bounds(rect)
            .with_background_color((14, 14, 16, 255))
            .with_custom_protocol(SCHEME.into(), move |_, request: Request<Vec<u8>>| {
                let path = request.uri().path().to_string();
                match sources.lock() {
                    Ok(sources) => serve(&path, &sources),
                    Err(_) => not_found(),
                }
            })
            .with_navigation_handler(|url| may_load(&url))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_on_page_load_handler(move |event, _| {
                // A page loading again asks for its scene again.
                if matches!(event, wry::PageLoadEvent::Started) {
                    hello.set(false);
                }
            })
            .with_ipc_handler(move |request: Request<String>| {
                let from = request.uri().to_string();
                match parse_message(&from, request.body(), &known.borrow()) {
                    Ok(message) => {
                        let _ = inbox.try_send(message);
                    },
                    Err(why) => {
                        if cfg!(debug_assertions) {
                            eprintln!("loomfox: design message refused ({why:?})");
                        }
                    },
                }
            })
            .build_as_child(window);
        match built {
            Ok(webview) => *self.webview.borrow_mut() = Some(webview),
            Err(failure) => *self.error.borrow_mut() = Some(t!("ds.canvas_failed", error = failure.to_string()).to_string()),
        }
    }
}

fn rect_of(bounds: gpui::Bounds<gpui::Pixels>) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
        size: wry::dpi::LogicalSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)).into(),
    }
}

/// The largest part of `area` none of `covers` is over, cut straight (left of, right of, above or
/// below each one that crosses it); None when too little is left to draw in.
pub fn uncovered(area: gpui::Bounds<gpui::Pixels>, covers: &[gpui::Bounds<gpui::Pixels>]) -> Option<gpui::Bounds<gpui::Pixels>> {
    use gpui::{Bounds, point, px, size};
    let mut area = area;
    for cover in covers {
        let (left, top, right, bottom) = (area.left(), area.top(), area.right(), area.bottom());
        if cover.left() >= right || cover.right() <= left || cover.top() >= bottom || cover.bottom() <= top {
            continue;
        }
        let cuts = [
            Bounds::from_corners(point(left, top), point(cover.left().max(left), bottom)),
            Bounds::from_corners(point(cover.right().min(right), top), point(right, bottom)),
            Bounds::from_corners(point(left, top), point(right, cover.top().max(top))),
            Bounds::from_corners(point(left, cover.bottom().min(bottom)), point(right, bottom)),
        ];
        let size_of = |bounds: &Bounds<gpui::Pixels>| f32::from(bounds.size.width.max(px(0.0))) * f32::from(bounds.size.height.max(px(0.0)));
        area = cuts.into_iter().max_by(|a, b| size_of(a).total_cmp(&size_of(b))).unwrap_or(Bounds { origin: area.origin, size: size(px(0.0), px(0.0)) });
    }
    (area.size.width >= gpui::px(40.0) && area.size.height >= gpui::px(40.0)).then_some(area)
}

/// Put in something drawn over the window (a toast): filling it, it tells `canvas` where it is
/// each frame, so the canvas's web view, which draws over all of GPUI, keeps out of its way.
pub fn covering(canvas: gpui::Entity<DesignCanvas>) -> impl IntoElement {
    gpui::canvas(move |bounds, _, cx| canvas.read(cx).cover(bounds), |_, _, _, _| {}).absolute().inset_0()
}

/// `text` as a JavaScript string literal.
fn js_string(text: &str) -> String {
    // JSON strings are JavaScript strings; the two line separators JSON leaves bare are escaped too.
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()).replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

impl Drop for DesignCanvas {
    fn drop(&mut self) {
        self.hide();
    }
}

impl Focusable for DesignCanvas {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DesignCanvas {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.redraw.set(false);
        let this = cx.entity();
        let failure = self.error.borrow().clone();
        div()
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(gpui::rgb(0x0E0E10))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let canvas = this.read(cx);
                        if canvas.suppressed.get() {
                            canvas.hide();
                            return;
                        }
                        canvas.place(bounds, window);
                    },
                )
                .size_full(),
            )
            .when_some(failure, |this, failure| {
                this.child(div().absolute().inset_0().p_8().text_sm().text_color(gpui::rgb(0xAAA9AD)).child(failure))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        Known {
            key: "booking/pick".into(),
            layers: HashMap::from([("a".to_string(), HashSet::from(["root".to_string(), "cta".to_string()]))]),
            bots: HashSet::from(["fern".to_string()]),
        }
    }

    fn parse(body: &str) -> Result<Message, Rejected> {
        parse_message(&editor_url(), body, &known())
    }

    #[test]
    fn the_web_view_keeps_out_of_what_covers_it() {
        use gpui::{Bounds, point, px, size};
        let area = Bounds { origin: point(px(100.0), px(50.0)), size: size(px(800.0), px(600.0)) };
        assert_eq!(uncovered(area, &[]), Some(area));
        // Outside it: nothing changes.
        assert_eq!(uncovered(area, &[Bounds { origin: point(px(950.0), px(50.0)), size: size(px(300.0), px(100.0)) }]), Some(area));
        // A toast over its bottom-right corner: the larger part left of it or above it.
        let toast = Bounds { origin: point(px(820.0), px(500.0)), size: size(px(380.0), px(120.0)) };
        let kept = uncovered(area, &[toast]).unwrap();
        assert!(!kept.intersects(&toast));
        assert_eq!(kept, Bounds { origin: point(px(100.0), px(50.0)), size: size(px(720.0), px(600.0)) });
        // Covered whole: none of it.
        assert_eq!(uncovered(area, &[area]), None);
    }

    #[test]
    fn messages_name_only_the_shown_page_and_its_layers() {
        assert_eq!(parse(r#"{"kind":"hello"}"#), Ok(Message::Hello));
        assert!(parse(r#"{"kind":"select","scene":"booking/pick","frame":"a","layer":"cta"}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"select","scene":"booking/other","frame":"a","layer":"cta"}"#), Err(Rejected::Stale));
        assert_eq!(parse(r#"{"kind":"select","scene":"booking/pick","frame":"b","layer":"cta"}"#), Err(Rejected::UnknownFrame));
        assert_eq!(parse(r#"{"kind":"select","scene":"booking/pick","frame":"a","layer":"nope"}"#), Err(Rejected::UnknownLayer));
        assert!(matches!(parse(r#"{"kind":"select","scene":"booking/pick","frame":"a","layer":"cta","x":1}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(parse(r#"{"kind":"navigate","url":"https://e"}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(parse("not json"), Err(Rejected::Malformed(_))));
        assert_eq!(parse_message("https://evil.example/editor.html", r#"{"kind":"hello"}"#, &known()), Err(Rejected::Origin));
        assert_eq!(parse_message(&format!("{}/doc/pick/a/index.html", origin()), r#"{"kind":"hello"}"#, &known()), Err(Rejected::Origin));
        let long = format!(r#"{{"kind":"prompt","scene":"booking/pick","frame":"a","layer":"cta","text":"{}","bot":"fern"}}"#, "x".repeat(MAX_MESSAGE));
        assert_eq!(parse(&long), Err(Rejected::TooLarge));
    }

    #[test]
    fn prompts_and_comments_need_words() {
        assert!(parse(r#"{"kind":"prompt","scene":"booking/pick","frame":"a","layer":"cta","text":"bigger","bot":"fern"}"#).is_ok());
        // Only a bot the scene offers; a comment names none.
        assert_eq!(parse(r#"{"kind":"prompt","scene":"booking/pick","frame":"a","layer":"cta","text":"bigger","bot":"wren"}"#), Err(Rejected::UnknownBot));
        assert!(matches!(parse(r#"{"kind":"prompt","scene":"booking/pick","frame":"a","layer":"cta","text":"bigger"}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(parse(r#"{"kind":"comment","scene":"booking/pick","frame":"a","layer":"cta","text":"x","bot":"fern"}"#), Err(Rejected::Malformed(_))));
        assert!(parse(r#"{"kind":"comment","scene":"booking/pick","frame":"a","layer":"cta","text":"버튼을 더 크게"}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"prompt","scene":"booking/pick","frame":"a","layer":"cta","text":"   ","bot":"fern"}"#), Err(Rejected::BadText));
        let many = format!(r#"{{"kind":"comment","scene":"booking/pick","frame":"a","layer":"cta","text":"{}"}}"#, "가".repeat(MAX_TEXT + 1));
        assert_eq!(parse(&many), Err(Rejected::BadText));
    }

    #[test]
    fn edits_carry_only_what_a_hand_edit_may_make() {
        let edit = |change: &str| parse(&format!(r#"{{"kind":"edit","scene":"booking/pick","frame":"a","layer":"cta","change":{change}}}"#));
        assert!(edit(r##"{"style":[["background-color","#2f7d6d"],["font-weight","700"]]}"##).is_ok());
        assert!(edit(r#"{"locked":true}"#).is_ok());
        assert!(edit(r#"{"link":"https://example.com"}"#).is_ok());
        assert!(edit(r#"{"link":null}"#).is_ok());
        assert_eq!(edit(r#"{"style":[["background","url(https://e/x.png)"]]}"#), Err(Rejected::BadEdit));
        assert_eq!(edit(r#"{"style":[["width","calc(100% - 1px)"]]}"#), Err(Rejected::BadEdit));
        assert_eq!(edit(r#"{"link":"javascript:alert(1)"}"#), Err(Rejected::BadEdit));
        assert!(matches!(edit(r#"{"html":"<img src=x>"}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(edit(r#"{"style":[["a","b"]],"locked":true}"#), Err(Rejected::Malformed(_))));
    }

    #[test]
    fn compare_names_two_ready_versions_of_the_shown_page() {
        let mut known = known();
        known.layers.insert("b".into(), HashSet::from(["root".to_string()]));
        let parse = |body: &str| parse_message(&editor_url(), body, &known);
        assert!(parse(r#"{"kind":"compare_set","scene":"booking/pick","left":"a","right":"b"}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"compare_set","scene":"booking/pick","left":"a","right":"a"}"#), Err(Rejected::SameVersion));
        assert_eq!(parse(r#"{"kind":"compare_set","scene":"booking/pick","left":"a","right":"waiting-0"}"#), Err(Rejected::UnknownFrame));
        assert_eq!(parse(r#"{"kind":"compare_set","scene":"booking/other","left":"a","right":"b"}"#), Err(Rejected::Stale));
        assert!(parse(r#"{"kind":"compare_use","scene":"booking/pick","frame":"b"}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"compare_use","scene":"booking/pick","frame":"c"}"#), Err(Rejected::UnknownFrame));
        assert_eq!(parse(r#"{"kind":"compare_use","scene":"other/x","frame":"a"}"#), Err(Rejected::Stale));
        assert!(parse(r#"{"kind":"compare_end","scene":"booking/pick"}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"compare_end","scene":"other/x"}"#), Err(Rejected::Stale));
        assert!(matches!(parse(r#"{"kind":"compare_end","scene":"booking/pick","left":"a"}"#), Err(Rejected::Malformed(_))));
    }

    #[test]
    fn drawn_layers_carry_only_numbers_and_text() {
        let edit = |change: &str| parse(&format!(r#"{{"kind":"edit","scene":"booking/pick","frame":"a","layer":"root","change":{change}}}"#));
        assert!(edit(r#"{"add":{"id":"n1a2b","shape":{"frame":{"x":10,"y":20.5,"width":120,"height":80}}}}"#).is_ok());
        assert!(edit(r#"{"add":{"id":"n1a2b","shape":{"text":{"x":10,"y":20,"text":"예약하기\nnow"}}}}"#).is_ok());
        assert!(edit(r#"{"add":{"id":"n1a2b","shape":{"path":{"points":[[0,0],[10,5],[20,0]]}}}}"#).is_ok());
        let Ok(Message::Edit { change, .. }) = edit(r#"{"add":{"id":"n1a2b","shape":{"frame":{"x":1,"y":2,"width":3,"height":4}}}}"#) else { panic!() };
        assert_eq!(change.change(), Change::Add(NewLayer { id: "n1a2b".into(), shape: Shape::Frame { x: 1.0, y: 2.0, width: 3.0, height: 4.0 } }));
        // Markup, extra fields, a bad id, sizes out of range, blank text, a one-point line.
        assert!(matches!(edit(r#"{"add":{"id":"n1","shape":{"frame":{"x":0,"y":0,"width":9,"height":9}},"html":"<b>x</b>"}}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(edit(r#"{"add":{"id":"n1","shape":{"frame":{"x":0,"y":0,"width":9,"height":9,"style":"x"}}}}"#), Err(Rejected::Malformed(_))));
        assert!(matches!(edit(r#"{"add":{"id":"n1","shape":{"html":"<img src=x>"}}}"#), Err(Rejected::Malformed(_))));
        assert_eq!(edit(r#"{"add":{"id":"bad id","shape":{"frame":{"x":0,"y":0,"width":9,"height":9}}}}"#), Err(Rejected::BadEdit));
        assert_eq!(edit(r#"{"add":{"id":"n1","shape":{"frame":{"x":0,"y":0,"width":0,"height":9}}}}"#), Err(Rejected::BadEdit));
        assert_eq!(edit(r#"{"add":{"id":"n1","shape":{"text":{"x":0,"y":0,"text":"  "}}}}"#), Err(Rejected::BadEdit));
        assert_eq!(edit(r#"{"add":{"id":"n1","shape":{"path":{"points":[[0,0]]}}}}"#), Err(Rejected::BadEdit));
        // The longest a drawn layer may be still fits in one message.
        let points = vec!["[12345.6,12345.6]"; loomfox_core::design::add::POINTS_MAX].join(",");
        assert!(edit(&format!(r#"{{"add":{{"id":"n1","shape":{{"path":{{"points":[{points}]}}}}}}}}"#)).is_ok());
        let text = "가".repeat(loomfox_core::design::add::TEXT_MAX);
        assert!(edit(&format!(r#"{{"add":{{"id":"n1","shape":{{"text":{{"x":0,"y":0,"text":"{text}"}}}}}}}}"#)).is_ok());
    }

    #[test]
    fn views_stay_in_bounds() {
        assert!(parse(r#"{"kind":"view","scene":"booking/pick","x":10.5,"y":-3,"zoom":1.5}"#).is_ok());
        assert_eq!(parse(r#"{"kind":"view","scene":"booking/pick","x":10,"y":0,"zoom":9}"#), Err(Rejected::BadView));
        assert_eq!(parse(r#"{"kind":"view","scene":"booking/pick","x":1e300,"y":0,"zoom":1}"#), Err(Rejected::BadView));
        assert_eq!(parse(r#"{"kind":"view","scene":"other/x","x":1,"y":0,"zoom":1}"#), Err(Rejected::Stale));
    }

    #[test]
    fn the_view_stays_on_its_own_origin() {
        assert!(may_load(&editor_url()));
        assert!(may_load(&format!("{}/doc/pick/a/index.html?r=1", origin())));
        assert!(may_load("about:blank"));
        for url in ["https://example.com", "file:///etc/passwd", "loomfox-design://localhostevil/x", "javascript:alert(1)", "data:text/html,x"] {
            assert!(!may_load(url), "{url}");
        }
    }

    fn sources(dir: &Path) -> Sources {
        let version = dir.join("a");
        std::fs::create_dir_all(version.join("assets/img")).unwrap();
        std::fs::write(version.join("index.html"), "<p data-lf-id=\"p\" onclick=\"x()\">Hi<script>alert(1)</script></p>").unwrap();
        std::fs::write(version.join("assets/img/a.png"), b"png").unwrap();
        std::fs::write(version.join("assets/notes.txt"), b"text").unwrap();
        std::fs::write(dir.join("secret.png"), b"secret").unwrap();
        std::os::unix::fs::symlink(dir.join("secret.png"), version.join("assets/link.png")).unwrap();
        Sources { page: "pick".into(), versions: HashMap::from([("a".to_string(), version)]), faces: vec![dir.join("secret.png")], layers: HashMap::new() }
    }

    fn header(response: &Response<Cow<'static, [u8]>>, name: &str) -> String {
        response.headers().get(name).and_then(|value| value.to_str().ok()).unwrap_or_default().to_string()
    }

    #[test]
    fn documents_are_served_clean_under_their_policy() {
        let dir = tempfile::tempdir().unwrap();
        let sources = sources(dir.path());
        let doc = serve("/doc/pick/a/index.html", &sources);
        assert_eq!(doc.status(), StatusCode::OK);
        let body = String::from_utf8_lossy(doc.body()).to_string();
        assert!(body.contains("Hi") && !body.contains("<script") && !body.contains("onclick"), "{body}");
        assert_eq!(header(&doc, "content-type"), "text/html; charset=utf-8");
        assert!(header(&doc, "content-security-policy").contains("sandbox allow-same-origin"));
        assert!(!header(&doc, "content-security-policy").contains("script-src"));
        let image = serve("/doc/pick/a/assets/img/a.png", &sources);
        assert_eq!((image.status(), header(&image, "content-type").as_str()), (StatusCode::OK, "image/png"));
        assert!(header(&image, "content-security-policy").contains("sandbox"));
        for path in [
            "/doc/other/a/index.html",
            "/doc/pick/b/index.html",
            "/doc/pick/a/assets/notes.txt",
            "/doc/pick/a/assets/link.png",
            "/doc/pick/a/assets/../../secret.png",
            "/doc/pick/a/assets/%2e%2e/%2e%2e/secret.png",
            "/doc/pick/a/version.toml",
            "/doc/pick/a/assets/.hidden.png",
            "/face/9",
            "/etc/passwd",
            "/editor.html/../x",
        ] {
            assert_eq!(serve(path, &sources).status(), StatusCode::NOT_FOUND, "{path}");
        }
        assert_eq!(serve("/face/0", &sources).status(), StatusCode::OK, "a picture named in the scene");
        assert_eq!(serve("/compare.js", &sources).status(), StatusCode::OK);
        assert_eq!(header(&serve("/compare.css", &sources), "content-type"), "text/css; charset=utf-8");
        let editor = serve("/editor.html", &sources);
        assert!(header(&editor, "content-security-policy").contains("connect-src 'none'"));
    }

    #[test]
    fn strings_reach_the_page_as_strings() {
        assert_eq!(js_string("a\"b</script>\u{2028}"), "\"a\\\"b</script>\\u2028\"");
    }

    /// A frame's label is as wide as the frame, and when it must shorten the version's name gives
    /// way before who drew it, down to its letter ("A…"); only then does "Fern, edited by you"
    /// shorten.
    #[test]
    fn a_label_shortens_the_name_before_who_drew_it() {
        let rule = |selector: &str| {
            let start = EDITOR_CSS.find(&format!("\n{selector}{{")).unwrap_or_else(|| panic!("{selector} is styled")) + selector.len() + 2;
            EDITOR_CSS[start..start + EDITOR_CSS[start..].find('}').unwrap()].to_string()
        };
        let shrink = |selector: &str| -> u32 {
            let body = rule(selector);
            let flex = body.split(';').find_map(|part| part.trim().strip_prefix("flex:")).unwrap_or_else(|| panic!("{selector} sets flex: {body}"));
            flex.split_whitespace().nth(1).unwrap().parse().unwrap()
        };
        assert!(shrink(".fn b") >= 100 * shrink(".fn .who"), "the name gives way first");
        assert!(EDITOR_JS.contains("name.style.minWidth = 'min(100%, ' + letterWidth(def.short"), "the name shortens down to its letter, no further");
        assert!(rule(".fn .who").contains("text-overflow:ellipsis"), "who drew it shortens only after the name");
        assert!(EDITOR_JS.contains("f.label.style.maxWidth = Math.max(0, f.w * view.zoom) + 'px';"), "the label may use the frame's width");
    }
}
