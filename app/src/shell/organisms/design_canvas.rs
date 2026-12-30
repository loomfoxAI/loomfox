//! The design canvas: one wry web view showing an editor page with the versions of a design's
//! page side by side. A web view is a native child view drawn above GPUI, so the canvas and
//! everything floating over it (frame names, selection, toolbar, prompt box, comment pins and
//! threads, the Properties card) live in the editor page; GPUI only places the view, hands it
//! what to show ([`Scene`]) and hides it under menus and dialogs, as Browser tabs do.
//!
//! The editor page and the version documents come from one custom protocol, so they share an
//! origin: the editor reads each version's DOM to hit-test it and read its styles. Versions
//! render in iframes sandboxed without `allow-scripts` and are served with a policy that allows
//! only inline styles and this origin's images and fonts. Only the shown page's ready versions
//! are served, each cleaned again as it is read ([`design::read_html`]), with the files of its
//! own `assets/` ([`design::read_asset`]). Nothing here touches the network.
//!
//! The editor page reports what you do through wry's IPC as typed JSON; [`parse_message`]
//! checks each one against what is shown (the frames, their layers, the page's comments) and the
//! load it belongs to, and the shell checks again before acting on it. Messages never name a
//! design or a page: the shell acts on the one it shows.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{Bounds, Context, EventEmitter, Pixels, Task, Window, canvas, div, prelude::*};
use loomfox_core::design::{self, Version, VersionState};
use serde::{Deserialize, Serialize};
use wry::http::{Request, Response, StatusCode, header};

const SCHEME: &str = "loomfox-design";
/// The largest IPC message the editor page may send.
const MAX_MESSAGE: usize = 48 * 1024;
/// The longest prompt, comment or reply.
const MAX_TEXT: usize = design::records::MOST_CHARS;
const MIN_ZOOM: f64 = 0.1;
const MAX_ZOOM: f64 = 8.0;
/// How far a view may be panned, in screen pixels.
const MAX_PAN: f64 = 1_000_000.0;
/// Where each design page's view is kept, in the app's state folder.
const VIEWS_FILE: &str = "design-views.json";
/// How many pages' views are kept; the least recently moved go first.
const MOST_VIEWS: usize = 500;

const EDITOR_HTML: &str = include_str!("design_canvas/editor.html");
const EDITOR_CSS: &str = include_str!("design_canvas/editor.css");
const EDITOR_JS: &str = include_str!("design_canvas/editor.js");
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

/// Where a design page's canvas is panned and zoomed: screen = board × zoom + (x, y).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl View {
    /// Whether it is a view the canvas could have been left at.
    fn sound(&self) -> bool {
        let pan_ok = |v: f64| v.is_finite() && v.abs() <= MAX_PAN;
        pan_ok(self.x) && pan_ok(self.y) && self.zoom.is_finite() && (MIN_ZOOM..=MAX_ZOOM).contains(&self.zoom)
    }
}

/// A kept view, with when it was last moved (for dropping the oldest).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Kept {
    #[serde(flatten)]
    view: View,
    at: u64,
}

thread_local! {
    /// The kept views, by page key ([`DesignCanvasView::show`]), read from the state folder once.
    static VIEWS: RefCell<Option<BTreeMap<String, Kept>>> = const { RefCell::new(None) };
}

fn with_views<T>(f: impl FnOnce(&mut BTreeMap<String, Kept>) -> T) -> T {
    VIEWS.with_borrow_mut(|views| f(views.get_or_insert_with(|| crate::ui_state::read(VIEWS_FILE))))
}

/// The view kept for the page `key`, when there is a sound one.
fn kept_view(key: &str) -> Option<View> {
    with_views(|views| views.get(key).map(|kept| kept.view)).filter(View::sound)
}

/// Keeps `view` for the page `key` in the state folder.
fn keep_view(key: &str, view: View) {
    if !view.sound() {
        return;
    }
    let kept = with_views(|views| {
        views.insert(key.to_string(), Kept { view, at: loomfox_core::time::now_secs() });
        while views.len() > MOST_VIEWS {
            let Some(oldest) = views.iter().min_by_key(|(_, kept)| kept.at).map(|(key, _)| key.clone()) else { break };
            views.remove(&oldest);
        }
        views.clone()
    });
    crate::ui_state::write(VIEWS_FILE, &kept);
}

/// What the canvas serves and what messages may name: the shown page's frames.
#[derive(Default)]
struct Shared {
    /// The load messages belong to ([`DesignMessage::generation`]).
    generation: u64,
    /// The shown page's ready versions, by id: the only documents served.
    served: HashMap<String, Version>,
    known: Known,
    /// The digest of each frame's document as it was last served on this load, by version id:
    /// what the person was shown.
    seen: HashMap<String, String>,
}

/// What messages may name: the frames shown and their layers, and the page's comments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// Each frame's layer ids, by version id; a frame that isn't ready has none.
    pub frames: HashMap<String, HashSet<String>>,
    /// The page's comments, by id.
    pub comments: HashSet<String>,
}

impl Known {
    fn frame(&self, frame: &str) -> Result<&HashSet<String>, Rejected> {
        self.frames.get(frame).ok_or(Rejected::UnknownFrame)
    }

    fn layer(&self, frame: &str, layer: Option<&str>) -> Result<(), Rejected> {
        let layers = self.frame(frame)?;
        match layer {
            Some(layer) if !layers.contains(layer) => Err(Rejected::UnknownLayer),
            _ => Ok(()),
        }
    }

    fn comment(&self, comment: &str) -> Result<(), Rejected> {
        if self.comments.contains(comment) { Ok(()) } else { Err(Rejected::UnknownComment) }
    }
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

/// A design document's response: UTF-8 HTML under the documents' policy, whatever it declares.
fn document_response(html: String) -> Response<Cow<'static, [u8]>> {
    respond(DOCUMENT_TYPE, Some(DOCUMENT_CSP), Cow::Owned(html.into_bytes()))
}

/// The media type of an asset kind ([`design::read_asset`]).
fn asset_type(kind: &str) -> &'static str {
    match kind {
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
        _ => "application/octet-stream",
    }
}

/// The address of `version`'s document on the canvas; it changes when the document does, so
/// its frame loads it again.
pub fn document_url(version: &Version) -> String {
    format!("/v/{}/{}/index.html", version.id, stamp(version))
}

/// How long a version's digest is taken as it is before it is worked out again for its
/// address. What is served, and what Use takes, is always checked against a fresh one.
const STAMP_FRESH: std::time::Duration = std::time::Duration::from_secs(2);

thread_local! {
    /// Each version's digest as last worked out for its address, by its folder, with when.
    static STAMPS: RefCell<HashMap<std::path::PathBuf, (String, std::time::Instant)>> = RefCell::new(HashMap::new());
}

/// A stamp for `version`'s document: its content digest (`design::content_digest`, the HTML
/// as shown and every asset), so any change to what it shows changes its address, whatever the
/// files' times say. Empty when the version can't be vouched for (nothing is served then).
fn stamp(version: &Version) -> String {
    STAMPS.with(|stamps| {
        let mut stamps = stamps.borrow_mut();
        if let Some((digest, at)) = stamps.get(&version.path)
            && at.elapsed() < STAMP_FRESH
        {
            return digest.clone();
        }
        let digest = design::content_digest(version).unwrap_or_default();
        stamps.insert(version.path.clone(), (digest.clone(), std::time::Instant::now()));
        digest
    })
}

/// Works `version`'s stamp out again next time: its content changed from what was served.
pub fn forget_stamp(version: &Version) {
    STAMPS.with(|stamps| stamps.borrow_mut().remove(&version.path));
}

/// Answers the custom protocol: the editor page, its files, and the shown versions' documents
/// and assets (`/v/{version}/{digest}/index.html`, `/v/{version}/{digest}/assets/…`). A
/// version's files are served only while its content is still the digest its address names;
/// a document served says so, with that digest (what the person saw, for Use). Anything else
/// is a 404.
/// A protocol answer, with the version id and digest of the document it served, if it served one.
type Served = (Response<Cow<'static, [u8]>>, Option<(String, String)>);

fn serve(path: &str, served: &HashMap<String, Version>) -> Served {
    match path {
        "/editor.html" => return (respond("text/html; charset=utf-8", Some(EDITOR_CSP), Cow::Borrowed(EDITOR_HTML.as_bytes())), None),
        "/editor.css" => return (respond("text/css; charset=utf-8", None, Cow::Borrowed(EDITOR_CSS.as_bytes())), None),
        "/editor.js" => return (respond("text/javascript; charset=utf-8", None, Cow::Borrowed(EDITOR_JS.as_bytes())), None),
        _ => {},
    }
    if let Some(name) = path.strip_prefix("/fonts/")
        && let Some((_, bytes)) = FONTS.iter().find(|(file, _)| *file == name)
    {
        return (respond("font/ttf", None, Cow::Borrowed(bytes)), None);
    }
    let Some(rest) = path.strip_prefix("/v/") else { return (not_found(), None) };
    let mut parts = rest.splitn(3, '/');
    let (Some(id), Some(stamp), Some(file)) = (parts.next(), parts.next(), parts.next()) else { return (not_found(), None) };
    if stamp.is_empty() || !stamp.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return (not_found(), None);
    }
    let Some(version) = served.get(id).filter(|version| version.state == VersionState::Ready) else { return (not_found(), None) };
    // Its content now, before and after reading the file: both must be what the address names.
    let current = || design::content_digest(version).filter(|digest| digest == stamp);
    if current().is_none() {
        return (not_found(), None);
    }
    let (response, document) = if file == "index.html" {
        match design::read_html(version) {
            Some(html) => (document_response(html), true),
            None => return (not_found(), None),
        }
    } else {
        match design::read_asset(version, file) {
            Some((bytes, kind)) => (respond(asset_type(&kind), Some(DOCUMENT_CSP), Cow::Owned(bytes)), false),
            None => return (not_found(), None),
        }
    };
    match current() {
        Some(digest) => (response, document.then(|| (id.to_string(), digest))),
        None => (not_found(), None),
    }
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    let mut response = Response::new(Cow::Borrowed(&b""[..]));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// Where a frame is in its drawing, as the canvas shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameState {
    Ready,
    Drawing,
    /// Left drawing by a bot that won't finish it.
    Stopped,
    Failed,
    /// A version an ask is still to bring.
    Waiting,
}

/// A word beside a frame's name, and its colour.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tag {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Picked,
    Built,
    Changed,
    Drawing,
}

/// What a frame offers under it: Use A, Make the task, or the task building it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Action {
    pub kind: ActionKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Use,
    MakeTask,
    Task,
}

/// One frame on the canvas: a version of the page, or one still to come.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Frame {
    /// The version's id; for a waiting frame, `wait-N`.
    pub id: String,
    /// "A · Calmer, two columns".
    pub name: String,
    /// Who drew it, as its own file says.
    pub who: Option<String>,
    /// The name is only the version's word: shown with a tooltip saying so.
    pub unverified: bool,
    pub tag: Option<Tag>,
    pub state: FrameState,
    /// Why it failed, or what to say instead of the version.
    pub note: Option<String>,
    /// Its document's address, when it is ready.
    pub doc: Option<String>,
    /// The version is picked: drawn with an orange edge.
    pub picked: bool,
    pub action: Option<Action>,
    /// The bot its prompt goes to, by name.
    pub bot: String,
}

/// A comment pinned on a frame: on a layer, or at a point of the version.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pin {
    pub id: String,
    /// Its number, as the Comments panel shows it.
    pub n: usize,
    pub frame: String,
    pub layer: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
}

/// One comment or reply in an open thread.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub who: String,
    pub you: bool,
    pub when: String,
    pub text: String,
    /// What came of sending yours, a line each, and whether each is a problem.
    pub notes: Vec<(String, bool)>,
}

/// The thread open beside its pin.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Thread {
    pub id: String,
    /// "On A · Book 10:30".
    pub place: String,
    pub entries: Vec<Entry>,
    /// Who answers what the reply box says.
    pub answers: String,
}

/// A live ask about a frame or one of its layers: what the canvas says beside it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Working {
    pub frame: String,
    pub layer: Option<String>,
    pub text: String,
}

/// What the canvas shows, as the shell sees it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Scene {
    pub frames: Vec<Frame>,
    pub pins: Vec<Pin>,
    pub thread: Option<Thread>,
    pub working: Vec<Working>,
    /// Who answers what the canvas's comment box says.
    pub comment_answers: String,
    /// Something that went wrong with the last thing sent, once each (its number and words).
    pub notice: Option<(u64, String)>,
    /// The words the page shows, by name; `{bot}` and `{kind}` are filled in there.
    pub words: BTreeMap<&'static str, String>,
}

/// What the editor page tells the app. Each names the load it belongs to (`gen`) and only
/// frames, layers and comments of the page shown.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesignMessage {
    /// The page loaded and wants what to show.
    Hello,
    /// A frame's document loaded.
    Loaded { r#gen: u64, frame: String, scripts_ran: bool, width: u32, height: u32 },
    /// A layer selected; no layer: the frame.
    Select { r#gen: u64, frame: String, layer: Option<String> },
    Deselect { r#gen: u64 },
    /// Words for the bot about a frame or one of its layers.
    Prompt { r#gen: u64, frame: String, layer: Option<String>, text: String },
    /// A comment on a frame or one of its layers.
    Comment { r#gen: u64, frame: String, layer: Option<String>, text: String },
    /// What a comment box (or, with `comment`, a thread's reply box) says so far.
    Draft { r#gen: u64, comment: Option<String>, text: String },
    /// The Properties card opened, or finished closing.
    Properties { r#gen: u64, open: bool },
    /// A thread opened beside its pin; None: closed.
    Thread { r#gen: u64, comment: Option<String> },
    Reply { r#gen: u64, comment: String, text: String },
    Resolve { r#gen: u64, comment: String },
    /// Use A under a frame (or Make the task).
    Use { r#gen: u64, frame: String },
    /// The task building a frame.
    OpenTask { r#gen: u64, frame: String },
    /// The canvas was panned or zoomed.
    View { r#gen: u64, x: f64, y: f64, zoom: f64 },
}

impl DesignMessage {
    /// The load it belongs to; None for [`DesignMessage::Hello`].
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Hello => None,
            Self::Loaded { r#gen, .. }
            | Self::Select { r#gen, .. }
            | Self::Deselect { r#gen }
            | Self::Prompt { r#gen, .. }
            | Self::Comment { r#gen, .. }
            | Self::Draft { r#gen, .. }
            | Self::Properties { r#gen, .. }
            | Self::Thread { r#gen, .. }
            | Self::Reply { r#gen, .. }
            | Self::Resolve { r#gen, .. }
            | Self::Use { r#gen, .. }
            | Self::OpenTask { r#gen, .. }
            | Self::View { r#gen, .. } => Some(*r#gen),
        }
    }
}

/// Why a message from the editor page was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// Not from the editor page.
    Origin,
    TooLarge,
    /// Not JSON, an unknown kind, a missing or extra field.
    Malformed,
    /// From a load that is no longer shown.
    Stale,
    UnknownFrame,
    UnknownLayer,
    UnknownComment,
    BadText,
    BadView,
}

/// Checks one IPC message: from the editor page, small, well-formed, from the load shown
/// (`generation`), naming only frames, layers and comments that are there.
pub fn parse_message(from: &str, body: &str, generation: u64, known: &Known) -> Result<DesignMessage, Rejected> {
    if from.split(['?', '#']).next() != Some(editor_url().as_str()) {
        return Err(Rejected::Origin);
    }
    if body.len() > MAX_MESSAGE {
        return Err(Rejected::TooLarge);
    }
    let message: DesignMessage = serde_json::from_str(body).map_err(|_| Rejected::Malformed)?;
    if message.generation().is_some_and(|r#gen| r#gen != generation) {
        return Err(Rejected::Stale);
    }
    let words = |text: &str| !text.trim().is_empty() && text.chars().count() <= MAX_TEXT;
    let draft = |text: &str| text.chars().count() <= MAX_TEXT;
    match &message {
        DesignMessage::Hello | DesignMessage::Deselect { .. } | DesignMessage::Properties { .. } => {},
        DesignMessage::Loaded { frame, .. } | DesignMessage::Use { frame, .. } | DesignMessage::OpenTask { frame, .. } => {
            known.frame(frame)?;
        },
        DesignMessage::Select { frame, layer, .. } => known.layer(frame, layer.as_deref())?,
        DesignMessage::Prompt { frame, layer, text, .. } | DesignMessage::Comment { frame, layer, text, .. } => {
            known.layer(frame, layer.as_deref())?;
            if !words(text) {
                return Err(Rejected::BadText);
            }
        },
        DesignMessage::Draft { comment, text, .. } => {
            if let Some(comment) = comment {
                known.comment(comment)?;
            }
            if !draft(text) {
                return Err(Rejected::BadText);
            }
        },
        DesignMessage::Thread { comment, .. } => {
            if let Some(comment) = comment {
                known.comment(comment)?;
            }
        },
        DesignMessage::Reply { comment, text, .. } => {
            known.comment(comment)?;
            if !words(text) {
                return Err(Rejected::BadText);
            }
        },
        DesignMessage::Resolve { comment, .. } => known.comment(comment)?,
        DesignMessage::View { x, y, zoom, .. } => {
            if !(View { x: *x, y: *y, zoom: *zoom }).sound() {
                return Err(Rejected::BadView);
            }
        },
    }
    Ok(message)
}

/// What the page is sent: the scene, with the load it belongs to and the view to start at.
#[derive(Serialize)]
struct Push<'a> {
    r#gen: u64,
    #[serde(flatten)]
    scene: &'a Scene,
}

/// The design canvas: the editor page in a web view over its area.
pub struct DesignCanvasView {
    webview: Rc<RefCell<Option<wry::WebView>>>,
    /// Set by the shell while a menu or dialog is open, or the canvas isn't on screen.
    suppressed: Rc<Cell<bool>>,
    /// Why the web view couldn't be embedded, if it couldn't.
    error: Rc<RefCell<Option<String>>>,
    shared: Arc<Mutex<Shared>>,
    /// The page shown ([`Self::show`]).
    key: RefCell<String>,
    /// The scene last sent, as sent (without the view).
    sent: RefCell<String>,
    /// The Properties card is open: the view covers `area` too.
    props: Rc<Cell<bool>>,
    /// The area beside and below the canvas the Properties card may cover (the Comments panel).
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
    inbox: async_channel::Sender<DesignMessage>,
    _pump: Task<()>,
}

impl EventEmitter<DesignMessage> for DesignCanvasView {}

impl DesignCanvasView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (inbox, messages) = async_channel::unbounded::<DesignMessage>();
        let _pump = cx.spawn(async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                let alive = this.update(cx, |this, cx| this.take(message, cx));
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            webview: Rc::default(),
            suppressed: Rc::new(Cell::new(true)),
            error: Rc::default(),
            shared: Arc::default(),
            key: RefCell::default(),
            sent: RefCell::default(),
            props: Rc::default(),
            area: Rc::default(),
            inbox,
            _pump,
        }
    }

    /// The load shown: messages from any other are refused.
    pub fn generation(&self) -> u64 {
        self.shared.lock().map_or(0, |shared| shared.generation)
    }

    /// Why the canvas can't show, when it can't: the shell shows the versions without it.
    pub fn failed(&self) -> bool {
        self.error.borrow().is_some()
    }

    /// Shows `scene` for the page `key` (unique to a design and page): `served` are its ready
    /// versions, `known` what messages may name. A new key starts a new load at the page's kept
    /// view; the same scene again sends nothing.
    pub fn show(&self, key: &str, scene: &Scene, served: HashMap<String, Version>, known: Known) {
        let generation = {
            let Ok(mut shared) = self.shared.lock() else { return };
            if *self.key.borrow() != key {
                shared.generation += 1;
                shared.seen.clear();
                *self.key.borrow_mut() = key.to_string();
                self.props.set(false);
            }
            shared.served = served;
            shared.known = known;
            shared.generation
        };
        let Ok(body) = serde_json::to_string(&Push { r#gen: generation, scene }) else { return };
        if *self.sent.borrow() == body {
            return;
        }
        *self.sent.borrow_mut() = body;
        self.push();
    }

    /// The digest of frame `id`'s document as it was served on this load: the content the
    /// person saw there, if it was shown at all.
    pub fn seen_digest(&self, id: &str) -> Option<String> {
        self.shared.lock().ok()?.seen.get(id).cloned()
    }

    /// Tests: answers `path` as the web view's protocol does, keeping what it served.
    #[cfg(test)]
    pub fn answer(&self, path: &str) -> StatusCode {
        let Ok(mut shared) = self.shared.lock() else { return StatusCode::INTERNAL_SERVER_ERROR };
        let (response, document) = serve(path, &shared.served);
        if let Some((id, digest)) = document {
            shared.seen.insert(id, digest);
        }
        response.status()
    }

    /// Forgets what it showed: the next scene is a new load, and nothing the page sends until
    /// then is taken (another design or page is about to show, or nothing).
    pub fn forget(&self) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.generation += 1;
            shared.served.clear();
            shared.known = Known::default();
            shared.seen.clear();
        }
        self.key.borrow_mut().clear();
        self.sent.borrow_mut().clear();
        self.props.set(false);
    }

    /// Sends the scene last shown to the page, with the view kept for its page.
    fn push(&self) {
        let body = self.sent.borrow().clone();
        if body.is_empty() {
            return;
        }
        let view = kept_view(&self.key.borrow()).and_then(|view| serde_json::to_string(&view).ok()).unwrap_or_else(|| "null".into());
        // Passed as JSON text and parsed there: nothing in it is read as script.
        let (Ok(body), Ok(view)) = (serde_json::to_string(&body), serde_json::to_string(&view)) else { return };
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.evaluate_script(&format!("window.lf&&window.lf.scene(JSON.parse({body}),JSON.parse({view}))"));
        }
    }

    /// A message that passed [`parse_message`]: what the canvas handles itself (a hello, a
    /// view to keep, where the card is) and, for everything else, the shell's.
    fn take(&mut self, message: DesignMessage, cx: &mut Context<Self>) {
        if message.generation().is_some_and(|r#gen| r#gen != self.generation()) {
            return;
        }
        match &message {
            DesignMessage::Hello => self.push(),
            DesignMessage::View { x, y, zoom, .. } => keep_view(&self.key.borrow(), View { x: *x, y: *y, zoom: *zoom }),
            DesignMessage::Loaded { frame, scripts_ran: true, .. } => eprintln!("loomfox: design frame {frame} ran a script; its sandbox failed"),
            DesignMessage::Loaded { .. } => {},
            _ => {
                if let DesignMessage::Properties { open, .. } = message {
                    self.props.set(open);
                    cx.notify();
                }
                cx.emit(message);
            },
        }
    }

    /// Runs `js` in the editor page; its result is printed (debug checks only).
    #[cfg(debug_assertions)]
    pub fn eval(&self, js: &str) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.evaluate_script_with_callback(js, |result| eprintln!("loomfox: design eval -> {result}"));
        }
    }

    /// Hides the native view. The canvas shows it again when it next paints.
    pub fn hide(&self) {
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.set_visible(false);
        }
    }

    /// Whether it is kept hidden (tests).
    #[cfg(test)]
    pub fn is_suppressed(&self) -> bool {
        self.suppressed.get()
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        self.suppressed.set(suppressed);
        if suppressed {
            self.hide();
        }
    }

    /// An element filling the area the Properties card may cover; put it, absolutely placed,
    /// over the canvas and the Comments panel beside it.
    pub fn area_probe(&self) -> impl IntoElement {
        let area = self.area.clone();
        canvas(move |bounds, _, _| area.set(Some(bounds)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    }

    fn place(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        // While the Properties card is open the view reaches over the area beside and below the
        // canvas; its top left stays put, so nothing on the canvas moves.
        let bounds = match (self.props.get(), self.area.get()) {
            (true, Some(area)) => Bounds::from_corners(bounds.origin, area.bottom_right().max(&bounds.bottom_right())),
            _ => bounds,
        };
        let rect = wry::Rect {
            position: wry::dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
            size: wry::dpi::LogicalSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)).into(),
        };
        if let Some(webview) = self.webview.borrow().as_ref() {
            let _ = webview.set_bounds(rect);
            let _ = webview.set_visible(true);
            return;
        }
        if self.error.borrow().is_some() {
            return;
        }
        let (serving, checking, inbox) = (self.shared.clone(), self.shared.clone(), self.inbox.clone());
        let built = wry::WebViewBuilder::new()
            .with_url(editor_url())
            .with_bounds(rect)
            .with_background_color((11, 11, 12, 255))
            .with_custom_protocol(SCHEME.into(), move |_, request: Request<Vec<u8>>| match serving.lock() {
                Ok(mut shared) => {
                    let (response, document) = serve(request.uri().path(), &shared.served);
                    if let Some((id, digest)) = document {
                        shared.seen.insert(id, digest);
                    }
                    response
                },
                Err(_) => not_found(),
            })
            .with_navigation_handler(|url| may_load(&url))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_ipc_handler(move |request: Request<String>| {
                let from = request.uri().to_string();
                let checked = match checking.lock() {
                    Ok(shared) => parse_message(&from, request.body(), shared.generation, &shared.known),
                    Err(_) => Err(Rejected::Stale),
                };
                match checked {
                    Ok(message) => {
                        let _ = inbox.try_send(message);
                    },
                    // Only why: the message holds the user's words.
                    Err(why) => eprintln!("loomfox: design message refused ({why:?})"),
                }
            })
            .build_as_child(window);
        match built {
            Ok(webview) => *self.webview.borrow_mut() = Some(webview),
            Err(failure) => *self.error.borrow_mut() = Some(format!("Couldn't show the design: {failure}")),
        }
    }
}

impl Drop for DesignCanvasView {
    fn drop(&mut self) {
        self.hide();
    }
}

impl Render for DesignCanvasView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        div().size_full().min_h_0().min_w_0().relative().child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let Some(this) = this.upgrade() else { return };
                    let view = this.read(cx);
                    if view.suppressed.get() {
                        view.hide();
                        return;
                    }
                    view.place(bounds, window);
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        Known {
            frames: HashMap::from([
                ("a".to_string(), HashSet::from(["book".to_string(), "title".to_string()])),
                ("b".to_string(), HashSet::from(["next".to_string()])),
                ("c".to_string(), HashSet::new()),
            ]),
            comments: HashSet::from(["c1".to_string()]),
        }
    }

    fn parse(body: &str) -> Result<DesignMessage, Rejected> {
        parse_message(&editor_url(), body, 3, &known())
    }

    #[test]
    fn accepts_what_the_editor_sends() {
        assert_eq!(parse(r#"{"kind":"select","gen":3,"frame":"a","layer":"book"}"#), Ok(DesignMessage::Select { r#gen: 3, frame: "a".into(), layer: Some("book".into()) }));
        assert_eq!(parse(r#"{"kind":"select","gen":3,"frame":"a","layer":null}"#), Ok(DesignMessage::Select { r#gen: 3, frame: "a".into(), layer: None }));
        assert_eq!(parse(r#"{"kind":"hello"}"#), Ok(DesignMessage::Hello));
        assert_eq!(parse(r#"{"kind":"deselect","gen":3}"#), Ok(DesignMessage::Deselect { r#gen: 3 }));
        for ok in [
            r#"{"kind":"prompt","gen":3,"frame":"a","layer":"book","text":"Make it calmer"}"#,
            r#"{"kind":"prompt","gen":3,"frame":"b","layer":null,"text":"Two steps"}"#,
            r#"{"kind":"comment","gen":3,"frame":"b","layer":"next","text":"이게 더 좋아요"}"#,
            r#"{"kind":"draft","gen":3,"comment":null,"text":""}"#,
            r#"{"kind":"draft","gen":3,"comment":"c1","text":"@Fern"}"#,
            r#"{"kind":"properties","gen":3,"open":true}"#,
            r#"{"kind":"thread","gen":3,"comment":"c1"}"#,
            r#"{"kind":"thread","gen":3,"comment":null}"#,
            r#"{"kind":"reply","gen":3,"comment":"c1","text":"Yes"}"#,
            r#"{"kind":"resolve","gen":3,"comment":"c1"}"#,
            r#"{"kind":"use","gen":3,"frame":"a"}"#,
            r#"{"kind":"open_task","gen":3,"frame":"a"}"#,
            r#"{"kind":"loaded","gen":3,"frame":"a","scripts_ran":false,"width":390,"height":844}"#,
            r#"{"kind":"view","gen":3,"x":-120.5,"y":40,"zoom":3}"#,
        ] {
            assert!(parse(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn refuses_other_loads_kinds_ids_and_fields() {
        assert_eq!(parse(r#"{"kind":"select","gen":2,"frame":"a","layer":"book"}"#), Err(Rejected::Stale));
        assert_eq!(parse(r#"{"kind":"select","gen":3,"frame":"z","layer":"book"}"#), Err(Rejected::UnknownFrame));
        assert_eq!(parse(r#"{"kind":"select","gen":3,"frame":"b","layer":"book"}"#), Err(Rejected::UnknownLayer), "a layer of another frame");
        assert_eq!(parse(r#"{"kind":"prompt","gen":3,"frame":"c","layer":"book","text":"x"}"#), Err(Rejected::UnknownLayer), "a frame not ready has none");
        assert_eq!(parse(r#"{"kind":"reply","gen":3,"comment":"c9","text":"x"}"#), Err(Rejected::UnknownComment));
        assert_eq!(parse(r#"{"kind":"thread","gen":3,"comment":"c2"}"#), Err(Rejected::UnknownComment));
        assert_eq!(parse(r#"{"kind":"edit","gen":3,"frame":"a","layer":"book","property":"fill","value":"red"}"#), Err(Rejected::Malformed), "nothing is edited from the canvas yet");
        assert_eq!(parse(r#"{"kind":"select","gen":3,"frame":"a","layer":"book","design":"other"}"#), Err(Rejected::Malformed), "no design or page is ever named");
        assert_eq!(parse(r#"{"kind":"use","gen":3,"frame":"a","page":"other"}"#), Err(Rejected::Malformed));
        assert_eq!(parse("not json"), Err(Rejected::Malformed));
        assert_eq!(parse_message("https://example.com/editor.html", r#"{"kind":"hello"}"#, 3, &known()), Err(Rejected::Origin));
        assert_eq!(parse(&format!(r#"{{"kind":"draft","gen":3,"comment":null,"text":"{}"}}"#, "x".repeat(MAX_MESSAGE))), Err(Rejected::TooLarge));
    }

    #[test]
    fn refuses_empty_or_long_text_and_odd_views() {
        assert_eq!(parse(r#"{"kind":"prompt","gen":3,"frame":"a","layer":"book","text":"   "}"#), Err(Rejected::BadText));
        assert_eq!(parse(r#"{"kind":"reply","gen":3,"comment":"c1","text":""}"#), Err(Rejected::BadText));
        let long = format!(r#"{{"kind":"comment","gen":3,"frame":"a","layer":null,"text":"{}"}}"#, "가".repeat(MAX_TEXT + 1));
        assert_eq!(parse(&long), Err(Rejected::BadText));
        assert_eq!(parse(r#"{"kind":"view","gen":3,"x":0,"y":0,"zoom":9}"#), Err(Rejected::BadView));
        assert_eq!(parse(r#"{"kind":"view","gen":3,"x":1e12,"y":0,"zoom":1}"#), Err(Rejected::BadView));
    }

    fn version(dir: &std::path::Path, id: &str, state: VersionState, html: &str) -> Version {
        let path = dir.join(id);
        std::fs::create_dir_all(path.join("assets")).unwrap();
        std::fs::write(path.join("index.html"), html).unwrap();
        std::fs::write(path.join("assets/a.png"), b"png").unwrap();
        Version {
            id: id.into(),
            label: id.to_uppercase(),
            title: None,
            author: design::Author::Imported,
            state,
            created: String::new(),
            note: None,
            path,
        }
    }

    #[test]
    fn serves_only_the_shown_ready_versions_under_a_strict_policy() {
        let dir = tempfile::tempdir().unwrap();
        let served = HashMap::from([
            ("a".to_string(), version(dir.path(), "a", VersionState::Ready, "<p data-lf-id=\"x\">Hi</p><script>alert(1)</script>")),
            ("b".to_string(), version(dir.path(), "b", VersionState::Drawing, "<p>half</p>")),
        ]);
        let page = serve("/editor.html", &served).0;
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()["Content-Security-Policy"], EDITOR_CSP);
        let digest = design::content_digest(&served["a"]).unwrap();
        let (doc, document) = serve(&format!("/v/a/{digest}/index.html"), &served);
        assert_eq!(doc.status(), StatusCode::OK);
        assert_eq!(document, Some(("a".to_string(), digest.clone())), "a document served says what it was");
        assert_eq!(doc.headers()[header::CONTENT_TYPE], DOCUMENT_TYPE);
        assert_eq!(doc.headers()["Content-Security-Policy"], DOCUMENT_CSP);
        assert!(!String::from_utf8_lossy(doc.body()).contains("script"), "cleaned again as it is read");
        let (image, document) = serve(&format!("/v/a/{digest}/assets/a.png"), &served);
        assert!(document.is_none());
        assert_eq!((image.status(), image.headers()[header::CONTENT_TYPE].to_str().unwrap()), (StatusCode::OK, "image/png"));
        for missing in [
            "/v/b/1f/index.html",
            "/v/z/1f/index.html",
            "/v/a/1f/index.html",
            "/v/a/1f/version.toml",
            "/v/a/1f/assets/../index.html",
            "/v/a/1f/assets/%2e%2e/index.html",
            "/v/a/zz/index.html",
            "/v/a//index.html",
            "/v/a/1f/../../b/1f/index.html",
            "/editor.html/../v/a",
            "/doc/original.html",
            "/",
        ] {
            assert_eq!(serve(missing, &served).0.status(), StatusCode::NOT_FOUND, "{missing}");
        }
        // An address for content it no longer has: nothing, even with the files' times unchanged.
        let asset = served["a"].path.join("assets/a.png");
        let at = std::fs::metadata(&asset).unwrap().modified().unwrap();
        std::fs::write(&asset, b"\x89PNG\r\n\x1a\nother").unwrap();
        std::fs::File::options().write(true).open(&asset).unwrap().set_modified(at).unwrap();
        assert_eq!(serve(&format!("/v/a/{digest}/index.html"), &served).0.status(), StatusCode::NOT_FOUND);
        assert_eq!(serve(&format!("/v/a/{digest}/assets/a.png"), &served).0.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn serves_every_document_as_utf8_whatever_it_declares() {
        let dir = tempfile::tempdir().unwrap();
        let served = HashMap::from([("a".to_string(), version(dir.path(), "a", VersionState::Ready, "<meta charset=\"windows-1252\"><p>카페</p>"))]);
        let digest = design::content_digest(&served["a"]).unwrap();
        let doc = serve(&format!("/v/a/{digest}/index.html"), &served).0;
        assert_eq!(doc.headers()[header::CONTENT_TYPE], DOCUMENT_TYPE);
        let body = String::from_utf8(doc.body().to_vec()).unwrap();
        assert!(body.contains("카페") && !body.contains("windows-1252"), "{body}");
    }

    #[test]
    fn the_web_view_stays_on_its_own_origin() {
        assert!(may_load(&editor_url()));
        assert!(may_load(&format!("{}/v/a/1/index.html", origin())));
        assert!(may_load("about:blank"));
        assert!(!may_load("https://example.com/"));
        assert!(!may_load(&format!("{}.evil.com/", origin())));
        assert!(!may_load("file:///etc/passwd"));
    }

    #[test]
    fn views_are_kept_only_when_sound() {
        assert!(View { x: 10.0, y: -4.0, zoom: 0.5 }.sound());
        assert!(!View { x: f64::NAN, y: 0.0, zoom: 1.0 }.sound());
        assert!(!View { x: 0.0, y: 0.0, zoom: 0.01 }.sound());
        keep_view("p", View { x: 1.0, y: 2.0, zoom: 3.0 });
        keep_view("q", View { x: 1.0, y: 2.0, zoom: 30.0 });
        assert_eq!(kept_view("p"), Some(View { x: 1.0, y: 2.0, zoom: 3.0 }));
        assert_eq!(kept_view("q"), None);
    }
}
