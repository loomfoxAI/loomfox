//! A design's page on the canvas ([`DesignCanvas`]): the shown page's versions as the canvas's
//! scene, and what is done there. A layer selected names the version Use picks; words for a bot
//! about a layer change that version where it is (a picked one stays, so they ask for a new
//! version); a comment on a layer goes to who it names, else every bot that can answer; a hand
//! edit is written to the version at once.

use std::collections::HashMap;
use std::time::UNIX_EPOCH;

use gpui::{App, Context};
use loomfox_core::design::edit::{self, Change, FONTS, SHADOWS};
use loomfox_core::design::records::{self, Anchor, NewAsk, NewComment};
use loomfox_core::design::{self, Author, Version, VersionState};

use super::{BLUE, CREAM, ORANGE, comments, drawn_by, prompt, shown_page, stalled};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::organisms::design_canvas::{CanvasEvent, Font, Frame, FrameState, Scene, Sources, Tag, document_src};

/// The words the canvas's editor uses, by key: `dse.<key>` in the locales.
const COPY: &[&str] = &[
    "across", "align", "align_bottom", "align_center", "align_left", "align_middle", "align_right", "align_top", "alignment", "appearance", "bold", "border",
    "bottom_short", "centre", "close", "colour", "comment", "corners", "corners_each", "dashed", "direction", "down", "end", "fill", "font", "font_size", "gap",
    "grow", "height", "italic", "layout", "left", "left_short", "limits", "line", "link", "link_set", "lock", "margin", "max_height", "max_width", "middle",
    "min_height", "min_width", "none", "opacity", "padding", "place_bottom", "place_center", "place_left", "place_middle", "place_right", "place_top", "position",
    "properties", "right", "right_short", "send", "shadow", "sides", "size", "solid", "spread", "start", "stretch", "text", "top_short", "underline", "weight",
    "width", "wrap", "absolute", "block", "grid", "stack", "in_flow", "fixed", "fill_parent", "fit_content", "small", "medium", "large", "ask_layer",
    "ask_version", "ask_no_bot", "comment_layer", "comment_version", "kind_button", "kind_field", "kind_group", "kind_heading", "kind_image", "kind_text",
    "link_bad", "locked_layer", "locked_parent", "locked_now", "unlocked_now", "unlock", "weight_100", "weight_200", "weight_300", "weight_400", "weight_500",
    "weight_600", "weight_700", "weight_800", "weight_900",
];

/// The names the font menu shows for [`FONTS`], in order.
const FONT_NAMES: [&str; 5] = ["Inter", "System", "Helvetica", "Georgia", "Times"];

fn tone(color: u32) -> &'static str {
    match color {
        BLUE => "blue",
        CREAM => "cream",
        _ => "orange",
    }
}

/// When `version`'s document last changed, for its address on the canvas.
fn stamp(version: &Version) -> u128 {
    std::fs::metadata(version.html_path()).and_then(|meta| meta.modified()).ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |at| at.as_nanos())
}

/// Who words about `version` go to: the bot that drew it, while it is hired and not paused,
/// else who draws unless you choose.
fn asked_bot(company: &CompanyView, view: &DesignView, version: Option<&Version>) -> Option<String> {
    let drew = version.and_then(|version| match &version.author {
        Author::Bot(id) => Some(id.clone()),
        _ => None,
    });
    drew.filter(|id| prompt::hired(company).iter().any(|fox| fox.id == *id && fox.paused_reason.is_none())).or_else(|| prompt::default_bot(company, Some(&view.design.project)))
}

impl Shell {
    /// The canvas's scene for `page` of `view`, and what it may read: each version as a frame
    /// (ready ones with their document), then one waiting frame for each version still to come.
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
        let picked = view.picked.get(&page.id);
        let stale = view.stale.get(&page.id);
        let now = loomfox_core::time::now_secs();
        let mut frames = Vec::new();
        let mut versions = HashMap::new();
        let mut layers = HashMap::new();
        for version in &page.versions {
            let stalled = stalled(view, &page.id, version, now);
            let built = picked == Some(&version.id) && view.tasks.get(&page.id).is_some_and(|(_, done)| *done);
            let tag = if built {
                Some((t!("ds.built").to_string(), CREAM))
            } else if picked == Some(&version.id) {
                Some((t!("ds.picked").to_string(), BLUE))
            } else if stale == Some(&version.id) {
                Some((t!("ds.changed_since").to_string(), ORANGE))
            } else if version.state == VersionState::Drawing && !stalled {
                Some((t!("ds.drawing_tag").to_string(), ORANGE))
            } else {
                None
            };
            let (state, note) = match version.state {
                VersionState::Ready => (FrameState::Ready, None),
                VersionState::Drawing if stalled => (FrameState::Stopped, Some(t!("ds.stopped_unsaved").to_string())),
                VersionState::Drawing => (FrameState::Drawing, None),
                VersionState::Failed => {
                    let why = version.note.clone().map(|why| t!("ds.failed_why", why = why).to_string()).unwrap_or_else(|| t!("ds.failed").into());
                    (FrameState::Failed, Some(why))
                },
            };
            let who = drawn_by(company, &version.author);
            let drew = match &version.author {
                Author::Bot(id) => company.profile(id).and_then(|fox| fox.portrait.as_ref()),
                _ => None,
            };
            let bot = asked_bot(company, view, Some(version));
            let src = (state == FrameState::Ready).then(|| {
                versions.insert(version.id.clone(), version.path.clone());
                layers.insert(version.id.clone(), self.outline(version).iter().map(|layer| layer.id.clone()).collect());
                document_src(&page.id, &version.id, stamp(version))
            });
            frames.push(Frame {
                id: version.id.clone(),
                name: match &version.title {
                    Some(title) => format!("{} · {title}", version.label),
                    None => version.label.clone(),
                },
                short: version.label.clone(),
                who_tip: who.as_ref().filter(|(_, unverified)| *unverified).map(|_| t!("ds.unverified_tip").to_string()),
                who: who.map(|(name, _)| name),
                face: face(drew),
                tag: tag.map(|(text, color)| Tag { text, tone: tone(color) }),
                state,
                note,
                src,
                bot_face: face(bot.as_deref().and_then(|id| company.profile(id)).and_then(|fox| fox.portrait.as_ref())),
                bot: bot.map(|id| prompt::bot_name(company, &id)),
                refusal: (picked == Some(&version.id)).then(|| t!("ds.picked_refusal", version = version.label.clone()).to_string()),
            });
        }
        // The versions live asks are still to bring.
        let mut waiting = 0;
        for (ask, _) in view.live_on(&page.id) {
            let new = design::asking::new_versions(&view.design, ask, &page.id);
            let drawing = new.iter().filter(|version| version.state == VersionState::Drawing).count();
            let more = (ask.count as usize).saturating_sub(design::asking::came(&view.design, ask, &page.id) + drawing);
            for _ in 0..if ask.target.is_some() { 0 } else { more } {
                let name = prompt::bot_name(company, &ask.bot);
                frames.push(Frame {
                    id: format!("waiting-{waiting}"),
                    name: t!("ds.waiting", bot = name).to_string(),
                    short: String::new(),
                    who: None,
                    who_tip: None,
                    face: face(company.profile(&ask.bot).and_then(|fox| fox.portrait.as_ref())),
                    tag: None,
                    state: FrameState::Waiting,
                    note: None,
                    src: None,
                    bot: None,
                    bot_face: None,
                    refusal: None,
                });
                waiting += 1;
            }
        }
        sources.versions = versions;
        sources.layers = layers;
        let scene = Scene {
            key: format!("{}/{}", view.design.id, page.id),
            design: view.design.name.clone(),
            frames,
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
            // lands on another page's version of the same letter.
            CanvasEvent::Prompt { scene, .. } | CanvasEvent::Comment { scene, .. } | CanvasEvent::Edit { scene, .. } if !self.ds_showing(scene, cx) => {},
            CanvasEvent::Prompt { version, layer, text, .. } => self.ds_ask_about(version, layer, text, cx),
            CanvasEvent::Comment { version, layer, text, .. } => self.ds_comment_on(version, layer, text, cx),
            CanvasEvent::Edit { version, layer, change, .. } => self.ds_edit(version, layer, change, cx),
        }
    }

    /// The design and page shown (Companies' design page, or the Design tab in front in Code
    /// mode), with its company.
    fn ds_on_canvas<'a>(&'a self, cx: &App) -> Option<(&'a CompanyView, &'a DesignView, &'a design::Page)> {
        let (_, id) = self.shown_design_key(cx)?;
        let company = self.current_company()?;
        let view = company.designs.iter().find(|view| view.design.id == id)?;
        let page = shown_page(view, self.ds.page.as_deref())?;
        Some((company, view, page))
    }

    /// Whether the canvas is on screen: a design is shown and its shown page has versions, or an
    /// ask is still to bring some.
    pub(in crate::shell) fn ds_canvas_wanted(&self, cx: &App) -> bool {
        self.ds_on_canvas(cx).is_some_and(|(_, view, page)| super::canvas_wanted(view, page))
    }

    /// Whether `scene` (`design/page`) is the one shown.
    fn ds_showing(&self, scene: &str, cx: &App) -> bool {
        self.ds_on_canvas(cx).is_some_and(|(_, view, page)| format!("{}/{}", view.design.id, page.id) == scene)
    }

    fn ds_toast(&self, text: &str, cx: &mut Context<Self>) {
        self.ds.canvas.read(cx).toast(text);
    }

    /// Words for a bot about `layer` of `version`: it changes the version where it is, or, when
    /// the version is picked, draws a new one.
    pub(in crate::shell) fn ds_ask_about(&mut self, version: &str, layer: &str, text: &str, cx: &mut Context<Self>) {
        let Some((company, view, page)) = self.ds_on_canvas(cx) else { return };
        let Some(found) = page.version(version) else { return };
        let Some(bot) = asked_bot(company, view, Some(found)) else {
            let why = t!("ds.no_bots").to_string();
            return self.ds_toast(&why, cx);
        };
        let picked = view.picked.get(&page.id) == Some(&found.id);
        let target = (!picked).then(|| (found.id.clone(), layer.to_string()));
        let new = NewAsk { bot: bot.clone(), text: text.to_string(), pages: vec![page.id.clone()], count: 1, target };
        let (path, made, name) = (company.path.clone(), view.design.clone(), prompt::bot_name(company, &bot));
        match records::ask(&path, &made, new) {
            Ok(ask) => {
                self.send_ask(path, made, ask, cx);
                self.ds_toast(&t!("ds.sent_to", bot = name), cx);
            },
            Err(why) => self.ds_toast(&why, cx),
        }
        self.reload(cx);
        cx.notify();
    }

    /// A comment on `layer` of `version`, sent to who it names, else every bot that can answer.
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
                self.send_comment(path, made, comment.id.clone(), message, bots, cx);
                self.ds_toast(&t!("ds.comment_posted", who = who), cx);
            },
            Err(why) => self.ds_toast(&why, cx),
        }
        self.reload(cx);
        cx.notify();
    }

    /// Writes a hand edit to `layer` of `version` at once (a small file, so on this thread: edits
    /// made one after another land in order).
    pub(in crate::shell) fn ds_edit(&mut self, version: &str, layer: &str, change: &Change, cx: &mut Context<Self>) {
        let Some((company, view, page)) = self.ds_on_canvas(cx) else { return };
        let (path, id, page) = (company.path.clone(), view.design.id.clone(), page.id.clone());
        match edit::edit_layer(&path, &id, &page, version, layer, change) {
            Ok(saved) => {
                self.ds.canvas.read(cx).saved(version, &document_src(&page, version, stamp(&saved)));
                self.reload(cx);
            },
            Err(why) => self.ds.canvas.read(cx).refused(version, &why),
        }
        cx.notify();
    }
}
