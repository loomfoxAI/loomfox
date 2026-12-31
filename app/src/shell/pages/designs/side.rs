//! The right column of a design's page: its tabs (Comments, Layers, Versions) and the last two.
//! Layers is the selected version's layers as a tree: a row selects its layer on the canvas, a
//! layer selected there lights its row, and each row's lock locks or unlocks it the way the
//! canvas's Lock does. Versions lists the page's versions with who made them, when, and which
//! is picked; one pressed is selected and brought into view on the canvas. Everything named
//! here goes to the canvas, which acts only on what its current scene has.

use std::collections::HashMap;

use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px};
use loomfox_core::design::records::Comment;
use loomfox_core::design::{self, Layer, Version, VersionState};

use super::{BLUE, CREAM, DIM, FG, HOVER, LINE, MUTED, ORANGE, SEG_ON, ago, drawn_by, hex, stalled};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::probed_wide;
use crate::tokens::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, HASH, HEADING, IMAGE, LAYOUT, LOCK, RECTANGLE_HORIZONTAL, TEXT_CURSOR_INPUT, TYPE, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::tooltip::Tooltip;

/// Which tab the right column shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::shell) enum SideTab {
    #[default]
    Comments,
    Layers,
    Versions,
}

/// What a layer is, in the canvas's words (`dse.kind_*`), by its tag, with its icon.
fn kind(tag: &str) -> (String, &'static [u8]) {
    let (word, glyph) = match tag {
        "button" => (t!("dse.kind_button"), RECTANGLE_HORIZONTAL),
        "input" | "textarea" | "select" => (t!("dse.kind_field"), TEXT_CURSOR_INPUT),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => (t!("dse.kind_heading"), HEADING),
        "img" | "svg" | "picture" => (t!("dse.kind_image"), IMAGE),
        "p" | "span" | "label" | "li" | "strong" | "em" | "small" | "b" | "i" | "blockquote" | "figcaption" | "a" => (t!("dse.kind_text"), TYPE),
        _ => (t!("dse.kind_group"), LAYOUT),
    };
    (word.to_string(), glyph)
}

/// One row of the Layers tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Row {
    pub id: String,
    pub depth: usize,
    /// Its text, else what it is.
    pub name: String,
    pub kind: String,
    pub glyph: &'static [u8],
    /// Locked itself.
    pub locked: bool,
    /// In a locked layer.
    pub inside_locked: bool,
}

/// `layers` (in document order) as rows of a tree: each under the layer it is in.
pub(in crate::shell) fn tree(layers: &[Layer]) -> Vec<Row> {
    let mut depth: HashMap<&str, usize> = HashMap::new();
    let mut locked: HashMap<&str, bool> = HashMap::new();
    layers
        .iter()
        .map(|layer| {
            let parent = layer.parent.as_deref();
            let at = parent.and_then(|id| depth.get(id)).map_or(0, |up| up + 1);
            let inside = parent.and_then(|id| locked.get(id)).copied().unwrap_or(false);
            depth.insert(&layer.id, at);
            locked.insert(&layer.id, inside || layer.locked);
            let (kind, glyph) = kind(&layer.tag);
            Row { id: layer.id.clone(), depth: at, name: if layer.text.is_empty() { kind.clone() } else { layer.text.clone() }, kind, glyph, locked: layer.locked, inside_locked: inside }
        })
        .collect()
}

/// The version the Layers tab shows: the one selected on the canvas, else the picked one, else
/// the newest; ready ones only.
pub(in crate::shell) fn layers_version<'a>(view: &DesignView, page: &'a design::Page, selected: Option<&str>) -> Option<&'a Version> {
    let ready = |id: &str| page.version(id).filter(|version| version.state == VersionState::Ready);
    selected.and_then(ready).or_else(|| view.picked.get(&page.id).and_then(|id| ready(id))).or_else(|| page.versions.iter().rev().find(|version| version.state == VersionState::Ready))
}

/// "Fern, edited by you · 2m ago": who drew a version (marked when you changed it by hand, as
/// the canvas marks it) and when it was made; the parts it has.
pub(in crate::shell) fn byline(who: Option<String>, edited: bool, when: String) -> String {
    let who = match (who, edited) {
        (Some(who), true) => Some(t!("ds.edited_by_you_after", who = who).to_string()),
        (None, true) => Some(t!("ds.edited_by_you").to_string()),
        (who, false) => who,
    };
    who.into_iter().chain((!when.is_empty()).then_some(when)).collect::<Vec<_>>().join(" · ")
}

impl Shell {
    /// The right column's tab row.
    pub(super) fn ds_side_tabs(&self, cx: &mut Context<Self>) -> Div {
        let tabs = [(SideTab::Comments, "ds.comments_tab", "ds-tab-comments"), (SideTab::Layers, "ds.layers_tab", "ds-tab-layers"), (SideTab::Versions, "ds.versions_tab", "ds-tab-versions")];
        div().flex_none().flex().gap(px(16.0)).px(px(12.0)).pt(px(12.0)).border_b_1().border_color(hex(LINE)).children(tabs.into_iter().map(|(tab, key, name)| {
            let on = self.ds.side == tab;
            probed(
                name,
                div()
                    .id(name)
                    .pb(px(9.0))
                    .border_b_2()
                    .border_color(if on { hex(ORANGE) } else { gpui::transparent_black() })
                    .text_size(px(13.5))
                    .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .text_color(if on { hex(FG) } else { hex(DIM) })
                    .cursor_pointer()
                    .hover(|style| style.text_color(hex(FG)))
                    .child(t!(key).to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ds.side = tab;
                        cx.notify();
                    })),
            )
        }))
    }

    /// The right column: the tab chosen, under the tab row.
    pub(super) fn design_side(&self, company: &CompanyView, view: &DesignView, page: Option<&design::Page>, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let body = match (self.ds.side, page) {
            (SideTab::Comments, _) | (_, None) => return self.design_comments(company, view, page, theme, cx),
            (SideTab::Layers, Some(page)) => self.design_layers(company, view, page, cx),
            (SideTab::Versions, Some(page)) => self.design_version_list(company, view, page, cx),
        };
        div()
            .flex_none()
            .w(px(320.0))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(hex(LINE))
            .child(self.ds_side_tabs(cx))
            .child(body)
            .into_any_element()
    }

    /// Layers: each version of the page as a root, newest last as on the canvas; the shown one
    /// (selected on the canvas, else picked, else the newest ready one) open with its layers as a
    /// tree under it. Pressing a root shows that version.
    fn design_layers(&self, company: &CompanyView, view: &DesignView, page: &design::Page, cx: &mut Context<Self>) -> AnyElement {
        if page.versions.is_empty() {
            return div()
                .flex_1()
                .p(px(12.0))
                .child(probed_wide("ds-layers-none", div().w_full().text_size(px(13.0)).line_height(px(19.0)).text_color(hex(MUTED)).child(t!("ds.layers_none").to_string())))
                .into_any_element();
        }
        let selected = self.ds.selection.as_ref().filter(|selection| page.version(&selection.version).is_some());
        let shown = layers_version(view, page, selected.map(|selection| selection.version.as_str()));
        let scene = super::on_canvas::scene_key(company, view, page);
        let now = loomfox_core::time::now_secs();
        let mut list: Vec<AnyElement> = Vec::new();
        for (ix, version) in page.versions.iter().enumerate() {
            let open = shown.is_some_and(|shown| shown.id == version.id);
            let title = match &version.title {
                Some(title) => format!("{} · {title}", version.label),
                None => version.label.clone(),
            };
            let (aside, tone) = match version.state {
                VersionState::Drawing if stalled(view, &page.id, version, now) => (t!("ds.stopped_short").to_string(), ORANGE),
                VersionState::Drawing => (t!("ds.drawing_now").to_string(), ORANGE),
                VersionState::Failed => (t!("ds.failed").to_string(), ORANGE),
                VersionState::Ready => (drawn_by(company, &version.author).map(|(name, _)| name).unwrap_or_default(), DIM),
            };
            let (pick_scene, id) = (scene.clone(), version.id.clone());
            list.push(probed_wide(
                format!("ds-layers-version-{ix}"),
                div()
                    .id(("ds-layers-version", ix))
                    .w_full()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(4.0))
                    .pr(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(hex(HOVER)))
                    .child(icon(if open { CHEVRON_DOWN } else { CHEVRON_RIGHT }).size(px(12.0)).text_color(hex(DIM)))
                    .child(icon(HASH).size(px(13.0)).text_color(hex(DIM)))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(hex(FG)).child(title))
                    .when(!aside.is_empty(), |this| this.child(div().flex_none().text_size(px(12.0)).text_color(hex(tone)).child(aside)))
                    .on_click(cx.listener(move |this, _, _, cx| this.ds_show_version(&pick_scene, &id, cx))),
            ));
            if !open {
                continue;
            }
            let layers = self.outline(version);
            let rows = tree(&layers);
            let lit = selected.filter(|selection| selection.version == version.id).map(|selection| selection.layer.clone());
            list.extend(rows.iter().enumerate().map(|(ix, row)| self.layer_row(&scene, &version.id, row, ix, lit.as_deref() == Some(row.id.as_str()), cx)));
            if rows.is_empty() {
                list.push(probed_wide("ds-layers-empty", div().w_full().pl(px(40.0)).py(px(6.0)).text_size(px(13.0)).text_color(hex(MUTED)).child(t!("ds.layers_empty").to_string())));
            }
        }
        div().id("ds-layers").flex_1().min_h_0().overflow_y_scroll().p(px(8.0)).flex().flex_col().children(list).into_any_element()
    }

    /// One layer: its name and kind, indented under its parent, and its lock.
    fn layer_row(&self, scene: &str, version: &str, row: &Row, ix: usize, lit: bool, cx: &mut Context<Self>) -> AnyElement {
        let (pick_scene, pick_version, pick_layer) = (scene.to_string(), version.to_string(), row.id.clone());
        let (lock_scene, lock_version, lock_layer) = (scene.to_string(), version.to_string(), row.id.clone());
        let locked = row.locked || row.inside_locked;
        let tip = if row.locked {
            t!("dse.unlock").to_string()
        } else if row.inside_locked {
            t!("dse.locked_parent").to_string()
        } else {
            t!("dse.lock").to_string()
        };
        let lock = probed(
            format!("ds-layer-lock-{ix}"),
            Tooltip::new(("ds-layer-lock-tip", ix), tip).trigger(
                div()
                    .id(("ds-layer-lock", ix))
                    .size(px(22.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(hex(SEG_ON)))
                    .child(icon(LOCK).size(px(13.0)).text_color(if row.locked { hex(FG) } else if locked { hex(DIM) } else { hex(LINE) }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ds_lock_layer(&lock_scene, &lock_version, &lock_layer, cx);
                    })),
            ),
        );
        probed_wide(
            format!("ds-layer-{ix}"),
            div()
                .id(("ds-layer", ix))
                .w_full()
                .h(px(28.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .pl(px(26.0 + 14.0 * row.depth.min(12) as f32))
                .pr(px(4.0))
                .rounded(px(6.0))
                .when(lit, |this| this.bg(hex(SEG_ON)))
                .when(!lit, |this| this.hover(|style| style.bg(hex(HOVER))))
                .cursor_pointer()
                .child(icon(row.glyph).size(px(13.0)).text_color(hex(DIM)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).text_color(if lit { hex(FG) } else { hex(CREAM) }).child(row.name.clone()))
                .child(lock)
                .on_click(cx.listener(move |this, _, _, cx| this.ds_pick_layer(&pick_scene, &pick_version, &pick_layer, cx))),
        )
    }

    /// Versions: each version of the page, newest last as on the canvas, then how to use it.
    fn design_version_list(&self, company: &CompanyView, view: &DesignView, page: &design::Page, cx: &mut Context<Self>) -> AnyElement {
        let scene = super::on_canvas::scene_key(company, view, page);
        let comments: Vec<&Comment> = view.records.as_ref().map(|records| records.comments.iter().filter(|comment| comment.page == page.id && !comment.resolved).collect()).unwrap_or_default();
        let picked = view.picked.get(&page.id);
        let built = view.tasks.get(&page.id).is_some_and(|(_, done)| *done);
        let selected = self.ds.selection.as_ref().map(|selection| selection.version.as_str());
        let now = loomfox_core::time::now_secs();
        let comparable = page.versions.iter().filter(|version| version.state == VersionState::Ready).count() >= 2;
        let cards: Vec<AnyElement> = page
            .versions
            .iter()
            .enumerate()
            .map(|(ix, version)| {
                let is_picked = picked == Some(&version.id);
                let title = match &version.title {
                    Some(title) => format!("{} · {title}", version.label),
                    None => version.label.clone(),
                };
                let edited = view.records.as_ref().is_ok_and(|records| records.edited_by_you(&view.design, &page.id, &version.id));
                let byline = byline(drawn_by(company, &version.author).map(|(name, _)| name), edited, ago(&version.created));
                let open = comments.iter().filter(|comment| comment.version == version.id).count();
                let state = if is_picked && built {
                    Some((t!("ds.built").to_string(), CREAM))
                } else if is_picked && view.stale.get(&page.id) == Some(&version.id) {
                    Some((t!("ds.changed_since").to_string(), ORANGE))
                } else if is_picked {
                    Some((t!("ds.picked").to_string(), BLUE))
                } else {
                    match version.state {
                        VersionState::Drawing if stalled(view, &page.id, version, now) => Some((t!("ds.stopped_short").to_string(), ORANGE)),
                        VersionState::Drawing => Some((t!("ds.drawing_now").to_string(), ORANGE)),
                        VersionState::Failed => Some((t!("ds.failed").to_string(), ORANGE)),
                        VersionState::Ready => None,
                    }
                };
                let mut facts: Vec<String> = Vec::new();
                if open > 0 {
                    facts.push(crate::i18n::count(open, "ds.comments"));
                }
                let (scene, id) = (scene.clone(), version.id.clone());
                probed_wide(
                    format!("ds-version-row-{ix}"),
                    div()
                        .id(("ds-version-row", ix))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(if is_picked { hex(ORANGE) } else if selected == Some(version.id.as_str()) { hex(DIM) } else { hex(0x232326) })
                        .bg(if selected == Some(version.id.as_str()) { hex(SEG_ON) } else { hex(0x141416) })
                        .cursor_pointer()
                        .hover(|style| style.bg(hex(HOVER)))
                        .child(div().truncate().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(title))
                        .when(!byline.is_empty() || state.is_some() || !facts.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .line_height(px(17.0))
                                    .when(!byline.is_empty(), |this| this.child(div().flex_none().text_color(hex(DIM)).child(byline)))
                                    .children(state.map(|(text, color)| div().flex_none().text_color(hex(color)).child(text)))
                                    .children((!facts.is_empty()).then(|| div().truncate().text_color(hex(DIM)).child(facts.join(" · ")))),
                            )
                        })
                        .children(version.note.as_ref().filter(|note| !note.trim().is_empty()).map(|note| div().truncate().text_size(px(12.0)).line_height(px(17.0)).text_color(hex(MUTED)).child(note.trim().to_string())))
                        .children(self.version_actions(view, page, version, ix, comparable, cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.ds_show_version(&scene, &id, cx))),
                )
            })
            .collect();
        div()
            .id("ds-version-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(cards)
            .child(probed_wide("ds-versions-note", div().w_full().text_size(px(12.0)).line_height(px(17.0)).text_color(hex(DIM)).child(t!("ds.versions_note").to_string())))
            .into_any_element()
    }

    /// Under a ready version in Versions: Use A (Make the task once picked, nothing once its
    /// task is made), and Compare while the page has two ready versions.
    fn version_actions(&self, view: &DesignView, page: &design::Page, version: &Version, ix: usize, comparable: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if version.state != VersionState::Ready {
            return None;
        }
        let use_label = if view.records.is_err() {
            None
        } else if view.picked.get(&page.id) != Some(&version.id) {
            Some(t!("ds.use", version = version.label.clone()).to_string())
        } else {
            (!view.tasks.contains_key(&page.id)).then(|| t!("ds.make_task").to_string())
        };
        if use_label.is_none() && !comparable {
            return None;
        }
        let (page_id, use_id, compare_id) = (page.id.clone(), version.id.clone(), version.id.clone());
        Some(
            div()
                .flex()
                .gap(px(6.0))
                .pt(px(4.0))
                .children(use_label.map(|label| {
                    probed(
                        format!("ds-version-use-{ix}"),
                        Button::new(("ds-version-use", ix), label).variant(ButtonVariant::Default).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.ds_use_open(&page_id, &use_id, cx);
                        })),
                    )
                }))
                .when(comparable, |this| {
                    this.child(probed(
                        format!("ds-version-compare-{ix}"),
                        Button::new(("ds-version-compare", ix), t!("ds.compare").to_string()).variant(ButtonVariant::Outline).size(ButtonSize::Sm).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.ds_compare_open(Some(&compare_id), cx);
                        })),
                    ))
                })
                .into_any_element(),
        )
    }

    /// A Layers row pressed: its layer selected on the canvas, while `scene` is still shown.
    pub(in crate::shell) fn ds_pick_layer(&mut self, scene: &str, version: &str, layer: &str, cx: &mut Context<Self>) {
        self.ds.canvas.update(cx, |canvas, cx| canvas.select_layer(scene, version, layer, cx));
        cx.notify();
    }

    /// A Layers row's lock pressed: locked or unlocked on the canvas, which saves it.
    pub(in crate::shell) fn ds_lock_layer(&mut self, scene: &str, version: &str, layer: &str, cx: &mut Context<Self>) {
        self.ds.canvas.update(cx, |canvas, cx| canvas.toggle_lock(scene, version, layer, cx));
        cx.notify();
    }

    /// A version pressed (in Versions, or a Layers chip): selected and brought into view.
    pub(in crate::shell) fn ds_show_version(&mut self, scene: &str, version: &str, cx: &mut Context<Self>) {
        let root = self
            .ds_on_canvas(cx)
            .and_then(|(_, _, page)| page.version(version))
            .filter(|found| found.state == VersionState::Ready)
            .and_then(|found| self.outline(found).first().map(|layer| layer.id.clone()));
        self.ds.canvas.update(cx, |canvas, cx| canvas.reveal(scene, version, root.as_deref(), cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(id: &str, tag: &str, text: &str, parent: Option<&str>, locked: bool) -> Layer {
        Layer { id: id.into(), tag: tag.into(), text: text.into(), parent: parent.map(String::from), locked }
    }

    #[test]
    fn layers_nest_under_their_parent_and_a_locked_one_locks_what_is_in_it() {
        let layers = vec![
            layer("card", "div", "", None, true),
            layer("title", "h2", "Pick a time", Some("card"), false),
            layer("cta", "button", "Book", Some("title"), false),
            layer("free", "p", "Free", None, false),
        ];
        let rows = tree(&layers);
        let shape: Vec<(&str, usize, bool, bool)> = rows.iter().map(|row| (row.id.as_str(), row.depth, row.locked, row.inside_locked)).collect();
        assert_eq!(shape, vec![("card", 0, true, false), ("title", 1, false, true), ("cta", 2, false, true), ("free", 0, false, false)]);
        assert_eq!(rows[0].name, rows[0].kind, "a layer with no text is named for what it is");
        assert_eq!(rows[1].name, "Pick a time");
    }

    #[test]
    fn a_byline_says_only_what_it_knows() {
        assert_eq!(byline(Some("Fern".into()), true, "2m ago".into()), "Fern, edited by you · 2m ago");
        assert_eq!(byline(None, true, String::new()), "Edited by you");
        assert_eq!(byline(Some("Fern".into()), false, String::new()), "Fern");
        assert_eq!(byline(None, false, "now".into()), "now");
        assert_eq!(byline(None, false, String::new()), "");
    }
}
