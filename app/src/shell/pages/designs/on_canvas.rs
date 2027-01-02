//! A design's page on the canvas ([`DesignCanvas`]): every frame of the shown page as the
//! canvas's scene, and what is done there. A frame a bot is drawing shows as a skeleton with
//! its face, for as long as its run is on it (the same ask and run records the chat reads), and
//! a bot redrawing a frame shimmers over it. Words about a layer go only to the bots they
//! @-name, each drawing one new frame from that one; with no name they are your own note on
//! the layer. "Use this frame" marks a frame chosen ([`super::choose`]); a hand edit is written
//! to the frame at once.

use std::collections::HashMap;
use std::time::UNIX_EPOCH;

use gpui::{App, Context};
use loomfox_core::design::edit::{self, Change, FONTS, SHADOWS};
use loomfox_core::design::records::{self, Anchor, NewAsk, NewComment};
use loomfox_core::design::asking::State;
use loomfox_core::design::{self, Author, Version, VersionState};

use super::{comments, drawn_by, prompt, shown_page, stalled};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::organisms::design_canvas::{Bot, CanvasEvent, Font, Frame, FrameState, Scene, SelectNew, Sources, document_src};

/// The words the canvas's editor uses, by key: `dse.<key>` in the locales.
const COPY: &[&str] = &[
    "across", "align", "align_bottom", "align_center", "align_left", "align_middle", "align_right", "align_top", "alignment", "appearance", "bold", "border",
    "bottom_short", "centre", "close", "colour", "comment", "corners", "corners_each", "dashed", "direction", "down", "end", "fill", "font", "font_size", "gap",
    "grow", "height", "italic", "layout", "left", "left_short", "limits", "line", "link", "link_set", "lock", "margin", "max_height", "max_width", "middle",
    "min_height", "min_width", "none", "opacity", "padding", "place_bottom", "place_center", "place_left", "place_middle", "place_right", "place_top", "position",
    "properties", "right", "right_short", "send", "shadow", "sides", "size", "solid", "spread", "start", "stretch", "text", "top_short", "underline", "weight",
    "width", "wrap", "absolute", "block", "grid", "stack", "in_flow", "fixed", "fill_parent", "fit_content", "small", "medium", "large", "ask_layer",
    "ask_frame", "comment_layer", "comment_frame", "comment_hint", "use_frame", "chosen", "kind_button", "kind_field", "kind_group", "kind_heading", "kind_image", "kind_text",
    "link_bad", "locked_layer", "locked_parent", "locked_now", "unlocked_now", "unlock", "weight_100", "weight_200", "weight_300", "weight_400", "weight_500",
    "weight_600", "weight_700", "weight_800", "weight_900", "tool_select", "tool_frame", "tool_text", "tool_draw", "tool_comment", "tools", "hint_frame",
    "hint_text", "hint_draw", "text_new", "draw_on_frame", "drawing_wait",
];

/// The names the font menu shows for [`FONTS`], in order.
const FONT_NAMES: [&str; 5] = ["Inter", "System", "Helvetica", "Georgia", "Times"];

/// When `version`'s document last changed, for its address on the canvas.
fn stamp(version: &Version) -> u128 {
    std::fs::metadata(version.html_path()).and_then(|meta| meta.modified()).ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |at| at.as_nanos())
}

impl Shell {
    /// The canvas's scene for `page` of `view`, and what it may read: each frame (ready ones
    /// with their document), then a skeleton for each frame a bot is still to draw: one each
    /// that a live ask of yours is still to bring, and one for each bot on a comment of yours.
    pub(super) fn design_scene(&self, company: &CompanyView, view: &DesignView, page: &design::Page) -> (Scene, Sources) {
        let mut sources = Sources { page: page.id.clone(), ..Sources::default() };
        let mut face = |path: Option<&std::path::PathBuf>| {
            let path = path?;
            let n = match sources.faces.iter().position(|each| each == path) {
                Some(n) => n,
                None => {
                    sources.faces.push(path.clone());
                    sources.faces.len() - 1
                },
            };
            Some(format!("/face/{n}"))
        };
        let portrait = |id: &str| company.profile(id).and_then(|fox| fox.portrait.clone());
        let chosen = view.picked.get(&page.id);
        let now = loomfox_core::time::now_secs();
        let edited = view.records.as_ref().ok();
        let mut frames = Vec::new();
        let mut versions = HashMap::new();
        let mut layers = HashMap::new();
        for version in &page.versions {
            let stalled = stalled(view, &page.id, version, now);
            // Who is drawing it: the bot whose ask brought it, else the one its file names.
            let drawer = brought_by(view, &page.id, version).or_else(|| match &version.author {
                Author::Bot(id) => Some(id.clone()),
                _ => None,
            });
            let drawer_name = drawer.as_deref().map(|id| prompt::bot_name(company, id)).unwrap_or_else(|| t!("ds.a_bot").to_string());
            // A frame being drawn again over what it had: it shows what it had, shimmering.
            let redrawing = version.state == VersionState::Drawing && !stalled && loomfox_core::is_regular_file(&version.html_path());
            let (state, note) = match version.state {
                VersionState::Ready => (FrameState::Ready, None),
                VersionState::Drawing if redrawing => (FrameState::Ready, None),
                VersionState::Drawing if stalled => (FrameState::Stopped, Some(t!("ds.stopped_without", bot = drawer_name.clone()).to_string())),
                VersionState::Drawing => (FrameState::Drawing, None),
                VersionState::Failed => {
                    let why = version.note.clone().map(|why| t!("ds.failed_why", why = why).to_string()).unwrap_or_else(|| t!("ds.failed").into());
                    (FrameState::Failed, Some(why))
                },
            };
            let busy = (redrawing || state == FrameState::Drawing).then(|| t!("ds.is_drawing", bot = drawer_name.clone()).to_string());
            // Who drew it, and that you changed it by hand since (from Loomfox's own records).
            let who = drawn_by(company, &version.author);
            let by_you = edited.is_some_and(|records| records.edited_by_you(&view.design, &page.id, &version.id));
            let drew = match (&busy, &drawer, &version.author) {
                (Some(_), Some(id), _) | (None, _, Author::Bot(id)) => portrait(id),
                _ => None,
            };
            let src = (state == FrameState::Ready).then(|| {
                versions.insert(version.id.clone(), version.path.clone());
                layers.insert(version.id.clone(), self.outline(version).iter().map(|layer| layer.id.clone()).collect());
                document_src(&page.id, &version.id, stamp(version))
            });
            let titled = match &version.title {
                Some(title) => format!("{} · {title}", version.label),
                None => version.label.clone(),
            };
            frames.push(Frame {
                id: version.id.clone(),
                // A skeleton is named for the bot drawing it.
                name: if state == FrameState::Drawing { format!("{} · {}", version.label, busy.clone().unwrap_or_default()) } else { titled },
                short: version.label.clone(),
                who_tip: who.as_ref().filter(|(_, unverified)| *unverified && busy.is_none()).map(|_| t!("ds.unverified_tip").to_string()),
                who: match (&busy, who, by_you) {
                    (Some(busy), _, _) if state == FrameState::Ready => Some(busy.clone()),
                    (Some(_), _, _) => None,
                    (None, Some((name, _)), true) => Some(t!("ds.edited_by_you_after", who = name).to_string()),
                    (None, None, true) => Some(t!("ds.edited_by_you").to_string()),
                    (None, who, false) => who.map(|(name, _)| name),
                },
                face: face(drew.as_ref()),
                chosen: chosen == Some(&version.id),
                busy: redrawing,
                state,
                note,
                src,
                refusal: busy.clone().filter(|_| state == FrameState::Ready),
                tokens: if state == FrameState::Ready { self.colour_tokens(version).to_vec() } else { Vec::new() },
            });
        }
        // The frames live asks are still to bring: a skeleton each, named for the bot drawing it.
        // Waiting for your OK isn't drawing, so it shows none (the note above says so).
        let mut waiting = 0;
        let mut skeleton = |bot: &str, frames: &mut Vec<Frame>, face: &mut dyn FnMut(Option<&std::path::PathBuf>) -> Option<String>| {
            frames.push(Frame {
                id: format!("drawing-{waiting}"),
                name: t!("ds.is_drawing", bot = prompt::bot_name(company, bot)).to_string(),
                short: String::new(),
                who: None,
                who_tip: None,
                face: face(portrait(bot).as_ref()),
                chosen: false,
                busy: false,
                state: FrameState::Waiting,
                note: None,
                src: None,
                refusal: None,
                tokens: Vec::new(),
            });
            waiting += 1;
        };
        let mut asked: Vec<&str> = Vec::new();
        for (ask, state) in view.live_on(&page.id) {
            if !matches!(state, State::Sending | State::Drawing { .. }) {
                continue;
            }
            asked.push(&ask.bot);
            let new = design::asking::new_versions(&view.design, ask, &page.id);
            let drawing = new.iter().filter(|version| version.state == VersionState::Drawing).count();
            let more = (ask.count as usize).saturating_sub(design::asking::came(&view.design, ask, &page.id) + drawing);
            for _ in 0..more {
                skeleton(&ask.bot, &mut frames, &mut face);
            }
        }
        // A bot on a comment of yours, with no frame of its since: one skeleton until one comes
        // or its run ends.
        for bot in view.on_comments.get(&page.id).into_iter().flatten() {
            if !asked.contains(&bot.as_str()) {
                skeleton(bot, &mut frames, &mut face);
            }
        }
        // A page with nothing on it yet: one blank frame named after it, as a new Figma page has.
        if frames.is_empty() {
            frames.push(Frame {
                id: "empty".into(),
                name: page.name.clone(),
                short: page.name.chars().next().map(String::from).unwrap_or_default(),
                who: None,
                who_tip: None,
                face: None,
                chosen: false,
                busy: false,
                state: FrameState::Empty,
                note: Some(t!("ds.page_empty").to_string()),
                src: None,
                refusal: None,
                tokens: Vec::new(),
            });
        }
        // The bots a prompt may go to, each with their picture.
        let bots = prompt::hired(company)
            .into_iter()
            .filter(|fox| fox.paused_reason.is_none())
            .map(|fox| Bot { id: fox.id.clone(), name: fox.name.clone(), face: face(fox.portrait.as_ref()) })
            .collect();
        // Words you sent about a layer: their new frame, once it is ready.
        let select = self.ds.follow.as_ref().and_then(|(id, layer)| {
            let (ask, _) = view.asks.iter().find(|(ask, _)| ask.id == *id && ask.pages.iter().any(|asked| asked.page == page.id))?;
            let new = design::asking::new_versions(&view.design, ask, &page.id).into_iter().find(|version| version.state == VersionState::Ready)?;
            Some(SelectNew { ask: ask.id.clone(), version: new.id.clone(), layer: layer.clone() })
        });
        sources.versions = versions;
        sources.layers = layers;
        let scene = Scene {
            key: scene_key(company, view, page),
            design: view.design.name.clone(),
            frames,
            bots,
            select,
            copy: COPY
                .iter()
                .map(|key| {
                    let full = format!("dse.{key}");
                    (*key, t!(&full).to_string())
                })
                .collect(),
            fonts: FONTS.iter().zip(FONT_NAMES).map(|(value, name)| Font { name: name.into(), value: (*value).into() }).collect(),
            shadows: SHADOWS.iter().map(|shadow| (*shadow).to_string()).collect(),
        };
        (scene, sources)
    }

    /// Acts on what happened on the canvas.
    pub(in crate::shell) fn ds_canvas_event(&mut self, event: &CanvasEvent, cx: &mut Context<Self>) {
        match event {
            CanvasEvent::Selected(selection) => {
                self.ds.selection = selection.clone();
                cx.notify();
            },
            CanvasEvent::Properties(open) => {
                self.ds.props_open = *open;
                cx.notify();
            },
            // Made on a page no longer shown (you moved on before it arrived): dropped, so it never
            // lands on another page's frame of the same letter.
            CanvasEvent::Prompt { scene, .. } | CanvasEvent::Comment { scene, .. } | CanvasEvent::Edit { scene, .. } | CanvasEvent::Choose { scene, .. } if !self.ds_showing(scene, cx) => {},
            CanvasEvent::Prompt { version, layer, text, .. } => self.ds_ask_about(version, layer, text, cx),
            CanvasEvent::Comment { version, layer, text, .. } => self.ds_comment_on(version, layer, text, cx),
            CanvasEvent::Edit { version, layer, change, .. } => self.ds_edit(version, layer, change, cx),
            CanvasEvent::Choose { version, .. } => self.ds_choose(version, cx),
        }
    }

    /// The design and page shown (Companies' design page, or the Design tab in front in Code
    /// mode), with its company.
    pub(super) fn ds_on_canvas<'a>(&'a self, cx: &App) -> Option<(&'a CompanyView, &'a DesignView, &'a design::Page)> {
        let (_, id) = self.shown_design_key(cx)?;
        let company = self.current_company()?;
        let view = company.designs.iter().find(|view| view.design.id == id)?;
        let page = shown_page(view, self.ds.page.as_deref())?;
        Some((company, view, page))
    }

    /// Whether the canvas is on screen: a design is shown with a page (one with no frames yet
    /// shows a blank frame for it).
    pub(in crate::shell) fn ds_canvas_wanted(&self, cx: &App) -> bool {
        self.ds_on_canvas(cx).is_some()
    }

    /// Whether `scene` is the one shown.
    pub(super) fn ds_showing(&self, scene: &str, cx: &App) -> bool {
        self.ds_on_canvas(cx).is_some_and(|(company, view, page)| scene_key(company, view, page) == scene)
    }

    pub(super) fn ds_toast(&self, text: &str, cx: &mut Context<Self>) {
        self.ds.canvas.read(cx).toast(text);
    }

    /// Words in the canvas's box about `layer` of frame `version`: each bot they @-name draws one
    /// new frame from that frame, beside it (the frame stays as it is), and the first new one is
    /// selected once it shows. Words that name nobody are your own note on the layer, sent to
    /// no bot.
    pub(in crate::shell) fn ds_ask_about(&mut self, version: &str, layer: &str, text: &str, cx: &mut Context<Self>) {
        let Some((company, view, page)) = self.ds_on_canvas(cx) else { return };
        let Some(found) = page.version(version) else { return };
        let named: Vec<String> = comments::named_bots(company, text).into_iter().filter(|id| prompt::hired(company).iter().any(|fox| fox.id == *id && fox.paused_reason.is_none())).collect();
        if named.is_empty() {
            return self.ds_comment_on(version, layer, text, cx);
        }
        let (path, made, page, found) = (company.path.clone(), view.design.clone(), page.clone(), found.clone());
        let mut sent: Vec<String> = Vec::new();
        for bot in &named {
            let new = NewAsk { bot: bot.clone(), text: text.to_string(), pages: vec![page.id.clone()], count: 1, based_on: Some((found.id.clone(), layer.to_string())) };
            match records::ask(&path, &made, new) {
                Ok(ask) => {
                    if sent.is_empty() {
                        self.ds.follow = Some((ask.id.clone(), layer.to_string()));
                    }
                    sent.push(bot.clone());
                    self.send_ask(path.clone(), made.clone(), ask, cx);
                },
                Err(why) => self.ds_toast(&why, cx),
            }
        }
        if let Some(company) = self.current_company().filter(|_| !sent.is_empty()) {
            let who = comments::who_answers(company, &sent);
            self.ds_toast(&who, cx);
        }
        self.reload(cx);
        cx.notify();
    }

    /// A comment on `layer` of frame `version`, sent only to the bots it names (none: your note).
    pub(in crate::shell) fn ds_comment_on(&mut self, version: &str, layer: &str, text: &str, cx: &mut Context<Self>) {
        let Some((company, view, page)) = self.ds_on_canvas(cx) else { return };
        let to = comments::comment_to(company, text, None);
        let who = comments::who_answers(company, &to);
        let (path, made) = (company.path.clone(), view.design.clone());
        let new = NewComment {
            page: page.id.clone(),
            version: version.to_string(),
            anchor: Some(Anchor::Layer { layer: layer.to_string() }),
            author: Author::Person(loomfox_core::fox::GOD.into()),
            text: text.to_string(),
            to,
        };
        match records::comment(&path, &made, new) {
            Ok(comment) => {
                let message = design::comment_message(&made, &comment, None);
                let bots = comment.to.iter().map(|delivery| delivery.bot.clone()).collect();
                self.send_comment(path, made, comment.id.clone(), message, bots, Vec::new(), cx);
                self.ds_toast(&t!("ds.comment_posted", who = who), cx);
            },
            Err(why) => self.ds_toast(&why, cx),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Writes a hand edit to `layer` of frame `version` at once (a small file, so on this thread: edits
    /// made one after another land in order).
    pub(in crate::shell) fn ds_edit(&mut self, version: &str, layer: &str, change: &Change, cx: &mut Context<Self>) {
        let Some((company, view, page)) = self.ds_on_canvas(cx) else { return };
        let (path, id, page) = (company.path.clone(), view.design.id.clone(), page.id.clone());
        match edit::edit_layer(&path, &id, &page, version, layer, change) {
            // A drawn layer isn't on the page yet: the scene brings the document again, with it.
            Ok(_) if matches!(change, Change::Add(_)) => self.reload(cx),
            Ok(saved) => {
                self.ds.canvas.read(cx).saved(version, &document_src(&page, version, stamp(&saved)));
                self.reload(cx);
            },
            Err(why) => self.ds.canvas.read(cx).refused(version, &why),
        }
        cx.notify();
    }
}

/// The canvas's key for `page` of `view`: its company, design and page, so the same ids in
/// another company are another scene. The company shows as a hash, never as its folder.
pub(super) fn scene_key(company: &CompanyView, view: &DesignView, page: &design::Page) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    company.path.hash(&mut hasher);
    format!("{:016x}/{}/{}", hasher.finish(), view.design.id, page.id)
}

/// The bot whose ask (in Loomfox's own records) brought `version` of `page`, if one did: the
/// latest ask it is new to, as an earlier ask's frames are in a later one's `before`.
fn brought_by(view: &DesignView, page: &str, version: &Version) -> Option<String> {
    view.asks.iter().rev().find(|(ask, _)| design::asking::new_versions(&view.design, ask, page).iter().any(|each| each.id == version.id)).map(|(ask, _)| ask.bot.clone())
}
