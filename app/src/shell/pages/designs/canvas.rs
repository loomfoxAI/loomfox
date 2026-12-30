//! A design page's canvas: the shown page's versions in one web view ([`DesignCanvasView`]),
//! with what it shows (frames, comment pins, the open thread, asks drawing) and what comes back
//! from it (a selection, a prompt or a comment on a layer, a thread's reply, Use A). Everything
//! that comes back is checked again against the design as shown before anything is kept or
//! sent to a bot: the version is one of the shown page's, the layer one its document has, the
//! comment one of the page's.

use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use loomfox_core::design::records::{About, Anchor, NewAsk};
use loomfox_core::design::{self, Version, VersionState, asking};

use super::comments::{comment_to, delivery_lines, place, who_answers};
use super::{BLUE, CREAM, DesignView, MUTED, ago, author_name, drawn_by, hex, live_drawing, prompt, shown_page, stalled, version_tag};
use crate::data::CompanyView;
use crate::shell::Shell;
use crate::shell::organisms::design_canvas::{self as dc, Action, ActionKind, DesignMessage, Entry, Frame, FrameState, Known, Pin, Scene, Tag, Thread, Tone, Working};
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::Page;

#[cfg(test)]
thread_local! {
    /// Tests: whether design pages show the canvas (they have no window to put a web view in,
    /// so they show the versions as outlines unless a test asks).
    pub(in crate::shell) static CANVAS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether design pages show their versions on the canvas.
fn canvas_on() -> bool {
    #[cfg(test)]
    return CANVAS.with(std::cell::Cell::get);
    #[cfg(not(test))]
    true
}

/// The open comments of `page` pinned on its versions (on a layer, or at a point), each with
/// its number, in the Comments panel's order.
pub(in crate::shell) fn pin_numbers(view: &DesignView, page: &design::Page) -> Vec<(String, usize)> {
    let Ok(records) = &view.records else { return Vec::new() };
    records
        .comments
        .iter()
        .filter(|comment| comment.page == page.id && !comment.resolved && !comment.version.is_empty() && comment.anchor.is_some())
        .filter(|comment| page.version(&comment.version).is_some_and(|version| version.state == VersionState::Ready))
        .enumerate()
        .map(|(ix, comment)| (comment.id.clone(), ix + 1))
        .collect()
}

/// The words the canvas page shows, by name.
fn words() -> BTreeMap<&'static str, String> {
    let fill = |key: &str| t!(key, bot = "{bot}", kind = "{kind}").to_string();
    [
        ("ask_layer", fill("ds.cv_ask_layer")),
        ("ask_frame", fill("ds.cv_ask_frame")),
        ("comment_layer", fill("ds.cv_comment_layer")),
        ("comment_frame", fill("ds.cv_comment_frame")),
        ("sent", fill("ds.cv_sent")),
        ("comment_posted", fill("ds.cv_comment_posted")),
        ("read_only", fill("ds.cv_read_only")),
        ("kind_button", fill("ds.cv_kind_button")),
        ("kind_heading", fill("ds.cv_kind_heading")),
        ("kind_field", fill("ds.cv_kind_field")),
        ("kind_image", fill("ds.cv_kind_image")),
        ("kind_link", fill("ds.cv_kind_link")),
        ("kind_text", fill("ds.cv_kind_text")),
        ("kind_layer", fill("ds.cv_kind_layer")),
        ("comment", fill("ds.cv_comment")),
        ("properties", fill("ds.cv_properties")),
        ("send", fill("ds.cv_send")),
        ("close", fill("ds.cv_close")),
        ("zoom", fill("ds.cv_zoom")),
        ("zoom_in", fill("ds.cv_zoom_in")),
        ("zoom_out", fill("ds.cv_zoom_out")),
        ("zoom_fit", fill("ds.cv_zoom_fit")),
        ("zoom_selection", fill("ds.cv_zoom_selection")),
        ("resolve", fill("ds.resolve")),
        ("reply_placeholder", fill("ds.cv_reply_placeholder")),
        ("unverified", fill("ds.unverified_tip")),
        ("text", fill("ds.cv_text")),
        ("font", fill("ds.cv_font")),
        ("weight", fill("ds.cv_weight")),
        ("text_size", fill("ds.cv_text_size")),
        ("line", fill("ds.cv_line")),
        ("colour", fill("ds.cv_colour")),
        ("align", fill("ds.cv_align")),
        ("left", fill("ds.cv_left")),
        ("center", fill("ds.cv_center")),
        ("right", fill("ds.cv_right")),
        ("justify", fill("ds.cv_justify")),
        ("auto", fill("ds.cv_auto")),
        ("size", fill("ds.cv_size")),
        ("width", fill("ds.cv_width")),
        ("height", fill("ds.cv_height")),
        ("layout", fill("ds.cv_layout")),
        ("block", fill("ds.cv_block")),
        ("across", fill("ds.cv_across")),
        ("down", fill("ds.cv_down")),
        ("grid", fill("ds.cv_grid")),
        ("gap", fill("ds.cv_gap")),
        ("padding", fill("ds.cv_padding")),
        ("appearance", fill("ds.cv_appearance")),
        ("fill", fill("ds.cv_fill")),
        ("opacity", fill("ds.cv_opacity")),
        ("corners", fill("ds.cv_corners")),
        ("border", fill("ds.cv_border")),
        ("none", fill("ds.cv_none")),
    ]
    .into_iter()
    .collect()
}

impl Shell {
    /// Whether the shown design's versions are on the canvas (else outlined, as before).
    pub(super) fn canvas_shown(&self, cx: &gpui::App) -> bool {
        canvas_on() && !self.ds.canvas.read(cx).failed()
    }

    /// Whether the shown design page has something for the canvas to show: a version, or one
    /// an ask is still to bring (the canvas hides otherwise, over the page's empty line).
    pub(in crate::shell) fn canvas_has_frames(&self) -> bool {
        let Some(company) = self.current_company() else { return false };
        let Page::Design(id) = &self.co.page else { return false };
        let Some(view) = company.designs.iter().find(|view| view.design.id == *id) else { return false };
        shown_page(view, self.ds.page.as_deref()).is_some_and(|page| !page.versions.is_empty() || !live_drawing(view, page).1.is_empty())
    }

    /// The layer selected on the canvas, while it is a layer of a ready version of the shown
    /// page: its version and its id.
    pub(super) fn ds_selected_layer(&self) -> Option<(String, String)> {
        let (version, layer) = self.ds.selection.clone()?;
        let layer = layer?;
        let company = self.current_company()?;
        let Page::Design(id) = &self.co.page else { return None };
        let view = company.designs.iter().find(|view| view.design.id == *id)?;
        let found = shown_page(view, self.ds.page.as_deref())?.version(&version)?;
        self.outline(found).iter().any(|each| each.id == layer).then_some((version, layer))
    }

    /// A layer's name as people read it: its own words, else its tag.
    pub(super) fn ds_layer_name(&self, version: &Version, layer: &str) -> String {
        self.outline(version).iter().find(|each| each.id == layer).map(|each| if each.text.is_empty() { each.tag.clone() } else { each.text.clone() }).unwrap_or_else(|| layer.to_string())
    }

    /// Who a frame's prompt goes to: the bot whose ask drew that version, while it is hired,
    /// else the prompt box's. A version's own file says who drew it, but that is never taken
    /// as who to send to.
    fn frame_bot(&self, company: &CompanyView, view: &DesignView, page: &design::Page, version: &str) -> Option<String> {
        let hired = |id: &String| prompt::hired(company).iter().any(|fox| fox.id == *id && fox.paused_reason.is_none());
        view.asks
            .iter()
            .rev()
            .find(|(ask, _)| asking::new_versions(&view.design, ask, &page.id).iter().any(|each| each.id == version))
            .map(|(ask, _)| ask.bot.clone())
            .filter(hired)
            .or_else(|| self.ds.ask.chosen_bot(company, Some(&view.design.project)))
    }

    /// The canvas for the shown page, with what it is to show; the notes above it stay here.
    pub(super) fn design_canvas(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, cx: &mut Context<Self>) -> AnyElement {
        let area = div().id("ds-versions").flex_1().min_h_0().w_full().flex().flex_col();
        let Some(page) = page else { return area.into_any_element() };
        let (note, changed) = self.versions_notes(company, view, page, cx);
        let (_, waiting) = live_drawing(view, page);
        if page.versions.is_empty() && waiting.is_empty() {
            return area
                .children(note)
                .child(probed("ds-page-empty", div().p(px(24.0)).max_w(px(460.0)).text_size(px(14.0)).line_height(px(22.0)).text_color(hex(MUTED)).child(t!("ds.page_empty").to_string())))
                .into_any_element();
        }
        let (scene, served, known) = self.canvas_scene(company, view, page);
        let key = format!("{}\u{1f}{}\u{1f}{}", company.path.display(), view.design.uid, page.id);
        self.ds.canvas.read(cx).show(&key, &scene, served, known);
        area.children(note)
            .children(changed)
            // The web view takes the space left under the notes: absolute, so its size comes from here.
            .child(div().flex_1().min_h_0().w_full().relative().child(div().absolute().top_0().left_0().size_full().child(self.ds.canvas.clone())))
            .into_any_element()
    }

    /// What the canvas shows of `page`, the versions it may serve and what its messages may name.
    fn canvas_scene(&self, company: &CompanyView, view: &DesignView, page: &design::Page) -> (Scene, HashMap<String, Version>, Known) {
        let now = loomfox_core::time::now_secs();
        let picked = view.picked.get(&page.id);
        let mut served = HashMap::new();
        let mut known = Known::default();
        let bot_name = |version: &str| self.frame_bot(company, view, page, version).map(|bot| prompt::bot_name(company, &bot)).unwrap_or_default();
        let mut frames: Vec<Frame> = page
            .versions
            .iter()
            .map(|version| {
                let state = match version.state {
                    VersionState::Ready => FrameState::Ready,
                    VersionState::Failed => FrameState::Failed,
                    VersionState::Drawing if stalled(view, &page.id, version, now) => FrameState::Stopped,
                    VersionState::Drawing => FrameState::Drawing,
                };
                let note = match state {
                    FrameState::Failed => Some(version.note.clone().map(|why| t!("ds.failed_why", why = why).to_string()).unwrap_or_else(|| t!("ds.failed").into())),
                    FrameState::Stopped => Some(t!("ds.stopped_unsaved").into()),
                    _ => None,
                };
                if state == FrameState::Ready {
                    served.insert(version.id.clone(), version.clone());
                    known.frames.insert(version.id.clone(), self.outline(version).iter().map(|layer| layer.id.clone()).collect::<HashSet<_>>());
                }
                let tag = version_tag(view, &page.id, version, now).map(|(text, color)| {
                    let tone = match color {
                        CREAM => Tone::Built,
                        BLUE => Tone::Picked,
                        _ if picked != Some(&version.id) && view.stale.get(&page.id) == Some(&version.id) => Tone::Changed,
                        _ => Tone::Drawing,
                    };
                    Tag { text, tone }
                });
                let (who, unverified) = drawn_by(company, &version.author).map_or((None, false), |(name, unverified)| (Some(name), unverified));
                Frame {
                    id: version.id.clone(),
                    name: match &version.title {
                        Some(title) => format!("{} · {title}", version.label),
                        None => version.label.clone(),
                    },
                    who,
                    unverified,
                    tag,
                    state,
                    note,
                    doc: (state == FrameState::Ready).then(|| dc::document_url(version)),
                    picked: picked == Some(&version.id),
                    action: self.frame_action(company, view, &page.id, version),
                    bot: bot_name(&version.id),
                }
            })
            .collect();
        let (_, waiting) = live_drawing(view, page);
        frames.extend(waiting.into_iter().enumerate().map(|(ix, bot)| Frame {
            id: format!("wait-{ix}"),
            name: t!("ds.waiting", bot = prompt::bot_name(company, bot)).to_string(),
            who: None,
            unverified: false,
            tag: None,
            state: FrameState::Waiting,
            note: None,
            doc: None,
            picked: false,
            action: None,
            bot: prompt::bot_name(company, bot),
        }));

        let comments: Vec<&design::records::Comment> = view.records.as_ref().map(|records| records.comments.iter().filter(|comment| comment.page == page.id).collect()).unwrap_or_default();
        known.comments = comments.iter().map(|comment| comment.id.clone()).collect();
        let numbers = pin_numbers(view, page);
        let pins: Vec<Pin> = numbers
            .iter()
            .filter_map(|(id, n)| {
                let comment = comments.iter().find(|comment| comment.id == *id)?;
                let (layer, x, y) = match comment.anchor.as_ref()? {
                    Anchor::Layer { layer } => (Some(layer.clone()), None, None),
                    Anchor::Point { x, y } => (None, Some(*x), Some(*y)),
                };
                Some(Pin { id: id.clone(), n: *n, frame: comment.version.clone(), layer, x, y })
            })
            .collect();
        let draft = |thread: Option<&str>| if self.ds.draft.0.as_deref() == thread { self.ds.draft.1.as_str() } else { "" };
        let thread = self.ds.comment.open.as_deref().filter(|id| numbers.iter().any(|(each, _)| each == id)).and_then(|id| comments.iter().find(|comment| comment.id == id)).map(|comment| {
            let entry = |author: &design::Author, text: &str, created: &str, to: &[design::records::Delivery]| Entry {
                who: author_name(company, author),
                you: matches!(author, design::Author::Person(id) if id == loomfox_core::fox::GOD),
                when: ago(created),
                text: text.to_string(),
                notes: delivery_lines(company, to),
            };
            let mut entries = vec![entry(&comment.author, &comment.text, &comment.created, &comment.to)];
            entries.extend(comment.replies.iter().map(|reply| entry(&reply.author, &reply.text, &reply.created, &reply.to)));
            Thread {
                id: comment.id.clone(),
                place: place(self, Some(page), comment),
                entries,
                answers: who_answers(company, &comment_to(company, draft(Some(&comment.id)), Some(comment))),
            }
        });
        // An ask about a version or a layer of it, while its bot is drawing: said on the canvas.
        let working: Vec<Working> = view
            .live_on(&page.id)
            .filter_map(|(ask, _)| {
                let about = ask.about.as_ref()?;
                known.frames.contains_key(&about.version).then(|| Working {
                    frame: about.version.clone(),
                    layer: about.layer.clone(),
                    text: t!("ds.cv_working", bot = prompt::bot_name(company, &ask.bot)).to_string(),
                })
            })
            .collect();
        let scene = Scene {
            frames,
            pins,
            thread,
            working,
            comment_answers: who_answers(company, &comment_to(company, draft(None), None)),
            notice: self.ds.notice.clone(),
            words: words(),
        };
        (scene, served, known)
    }

    /// What a frame offers under it, as [`Shell::use_row`] does under an outlined version.
    fn frame_action(&self, company: &CompanyView, view: &DesignView, page: &str, version: &Version) -> Option<Action> {
        if version.state != VersionState::Ready || view.records.is_err() {
            return None;
        }
        if view.picked.get(page) != Some(&version.id) {
            return Some(Action { kind: ActionKind::Use, text: t!("ds.use", version = version.label.clone()).to_string() });
        }
        let Some((link, done)) = view.tasks.get(page) else {
            return Some(Action { kind: ActionKind::MakeTask, text: t!("ds.make_task").to_string() });
        };
        let name = link.id.clone().unwrap_or_else(|| format!("#{}", link.key));
        let status = company
            .projects
            .iter()
            .position(|project| project.id == link.project)
            .and_then(|at| company.task_rows().chain(company.cancelled_rows.iter()).find(|row| row.project == at && row.task.as_ref().is_some_and(|task| task.key == link.key)))
            .and_then(|row| row.task.as_ref())
            .map(|task| crate::shell::pages::tasks_page::status_title(task.status));
        let text = match (done, status) {
            (true, _) => t!("ds.built_in", task = name).to_string(),
            (false, Some(status)) => t!("ds.building_in", task = name, status = status).to_string(),
            (false, None) => t!("ds.building_in_bare", task = name).to_string(),
        };
        Some(Action { kind: ActionKind::Task, text })
    }

    /// What the canvas said, checked again against the design as shown, then acted on.
    pub(super) fn ds_canvas_message(&mut self, message: &DesignMessage, window: &mut Window, cx: &mut Context<Self>) {
        if message.generation() != Some(self.ds.canvas.read(cx).generation()) {
            return;
        }
        let Some((_, made, page_id)) = self.shown_design() else { return };
        let Some(page) = made.page(&page_id).cloned() else { return };
        // A ready version of the shown page, and (when named) a layer its document has.
        let ready = |frame: &str| page.version(frame).filter(|version| version.state == VersionState::Ready).cloned();
        let has = |version: &Version, layer: &Option<String>| layer.as_ref().is_none_or(|layer| design::layers(version).iter().any(|each| each.id == *layer));
        match message {
            DesignMessage::Select { frame, layer, .. } => {
                if let Some(version) = ready(frame).filter(|version| has(version, layer)) {
                    self.ds.selection = Some((version.id, layer.clone()));
                    self.ds.comment.on_selection = true;
                }
            },
            DesignMessage::Deselect { .. } => {
                self.ds.selection = None;
                self.ds.props = false;
            },
            DesignMessage::Prompt { frame, layer, text, .. } => {
                let Some(version) = ready(frame).filter(|version| has(version, layer)) else { return };
                let result = self.ds_ask_about(&version, layer.clone(), text.clone(), cx);
                self.canvas_notice(result.err());
            },
            DesignMessage::Comment { frame, layer, text, .. } => {
                let Some(version) = ready(frame).filter(|version| has(version, layer)) else { return };
                let anchor = layer.clone().map(|layer| Anchor::Layer { layer });
                let result = self.dsc_post(version.id, anchor, text.clone(), cx);
                self.canvas_notice(result.err());
            },
            DesignMessage::Draft { comment, text, .. } => self.ds.draft = (comment.clone(), text.clone()),
            DesignMessage::Properties { open, .. } => self.ds.props = *open,
            DesignMessage::Thread { comment, .. } => {
                let records = design::records::read(&self.current_company().map(|company| company.path.clone()).unwrap_or_default(), &made);
                self.ds.comment.open = comment.clone().filter(|id| records.comments.iter().any(|each| each.id == *id && each.page == page.id));
            },
            DesignMessage::Reply { comment, text, .. } => {
                let result = self.dsc_reply_text(comment, text.clone(), cx);
                self.canvas_notice(result.err());
            },
            DesignMessage::Resolve { comment, .. } => self.dsc_resolve(comment, true, cx),
            DesignMessage::Use { frame, .. } => {
                // Use takes the content the canvas was served, never the file as it is now.
                let Some(version) = ready(frame) else { return };
                let seen = self.ds.canvas.read(cx).seen_digest(frame);
                if seen.is_none() || seen != design::content_digest(&version) {
                    // Changed since it was shown: show it as it is now, and say so.
                    dc::forget_stamp(&version);
                    self.ds.use_error = Some(t!("ds.use_changed").into());
                    self.canvas_notice(Some(t!("ds.use_changed").into()));
                } else {
                    self.ds_use_open_seen(&page.id, frame, seen, cx);
                }
            },
            DesignMessage::OpenTask { frame, .. } => {
                let Some(company) = self.current_company() else { return };
                let Some(view) = company.designs.iter().find(|view| view.design.id == made.id) else { return };
                if view.picked.get(&page.id) == Some(frame)
                    && let Some((link, _)) = view.tasks.get(&page.id).cloned()
                {
                    self.ds_open_task(&link, window, cx);
                }
            },
            DesignMessage::Hello | DesignMessage::Loaded { .. } | DesignMessage::View { .. } => {},
        }
        cx.notify();
    }

    /// Says on the canvas what went wrong with what it sent, once.
    fn canvas_notice(&mut self, error: Option<String>) {
        if let Some(error) = error {
            let n = self.ds.notice.as_ref().map_or(1, |(n, _)| n + 1);
            self.ds.notice = Some((n, error));
        }
    }

    /// Asks the bot that drew `version` (see [`Shell::frame_bot`]) for a new version of the shown
    /// page from it, about `layer` of it when there is one: one version, this page only.
    fn ds_ask_about(&mut self, version: &Version, layer: Option<String>, text: String, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(company) = self.current_company() else { return Err(t!("ds.gone").into()) };
        let Page::Design(id) = &self.co.page else { return Err(t!("ds.gone").into()) };
        let Some(view) = company.designs.iter().find(|view| view.design.id == *id) else { return Err(t!("ds.gone").into()) };
        let Some(page) = shown_page(view, self.ds.page.as_deref()) else { return Err(t!("ds.gone").into()) };
        let Some(bot) = self.frame_bot(company, view, page, &version.id) else { return Err(t!("ds.no_bots").into()) };
        let (path, made, page) = (company.path.clone(), view.design.clone(), page.id.clone());
        let about = Some(About { version: version.id.clone(), layer });
        let asked = design::records::ask(&path, &made, NewAsk { bot, text, pages: vec![page], count: 1, about });
        let result = asked.map(|ask| self.send_ask(path, made, ask, cx));
        self.reload(cx);
        result
    }

    /// Debug builds: drives the canvas from a file without real input (`LOOMFOX_DEV_DESIGN_STEPS`).
    /// Each time the file appears it is read and removed: `@design ID` opens that design of the
    /// current company, `@page ID` one of its pages, `@thread ID` opens a comment's thread from
    /// the Comments panel, `@export on|off` opens or closes the Export menu, `@use off` closes Use's confirm, `@overlay on|off` opens or closes the shortcuts sheet over it; any
    /// other text runs in the canvas page.
    #[cfg(debug_assertions)]
    pub fn design_steps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(steps) = std::env::var_os("LOOMFOX_DEV_DESIGN_STEPS").map(std::path::PathBuf::from) else { return };
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let Ok(text) = std::fs::read_to_string(&steps) else { continue };
                let _ = std::fs::remove_file(&steps);
                let alive = this.update_in(cx, |this, window, cx| {
                    let text = text.trim();
                    match text.split_once(' ').unwrap_or((text, "")) {
                        ("@design", id) => {
                            if this.mode != crate::shell::COMPANIES_MODE {
                                this.set_mode(crate::shell::COMPANIES_MODE, window, cx);
                            }
                            this.open_design(id.to_string(), cx);
                        },
                        ("@page", id) => {
                            this.ds.page = Some(id.to_string());
                            this.ds.comment.reset();
                            this.ds.canvas_reset(cx);
                        },
                        ("@thread", id) => this.ds.comment.open = Some(id.to_string()),
                        ("@export", open) => {
                            this.ds.transfer.open = open == "on";
                            if let Page::Design(id) = &this.co.page {
                                this.ds.transfer.design = Some(id.clone());
                            }
                        },
                        ("@use", "off") => this.ds.use_a = None,
                        ("@overlay", "on") => this.bar.shortcuts = true,
                        ("@overlay", "off") => this.bar.shortcuts = false,
                        _ => this.ds.canvas.read(cx).eval(text),
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}
