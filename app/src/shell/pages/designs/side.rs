//! The right column of a design's page: its tabs (Comments, Layers) and Layers. Layers is each
//! frame of the page as a root, the shown one open with its layers as a tree: a row selects its
//! layer on the canvas, a layer selected there lights its row, and each row's lock locks or
//! unlocks it the way the canvas's Lock does. Everything named here goes to the canvas, which
//! acts only on what its current scene has.

use std::collections::HashMap;

use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px};
use loomfox_core::design::{self, Layer, Version, VersionState};

use super::{CREAM, DIM, FG, HOVER, LINE, MUTED, ORANGE, SEG_ON, drawn_by, hex, stalled};
use crate::data::{CompanyView, DesignView};
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::probed_wide;
use crate::tokens::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, HASH, HEADING, IMAGE, LAYOUT, LOCK, RECTANGLE_HORIZONTAL, TEXT_CURSOR_INPUT, TYPE, icon};
use crate::tokens::theme::Theme;
use crate::ui::tooltip::Tooltip;

/// Which tab the right column shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::shell) enum SideTab {
    #[default]
    Comments,
    Layers,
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

/// The frame the Layers tab shows: the one selected on the canvas, else the chosen one, else
/// the newest; ready ones only.
pub(in crate::shell) fn layers_version<'a>(view: &DesignView, page: &'a design::Page, selected: Option<&str>) -> Option<&'a Version> {
    let ready = |id: &str| page.version(id).filter(|version| version.state == VersionState::Ready);
    selected.and_then(ready).or_else(|| view.picked.get(&page.id).and_then(|id| ready(id))).or_else(|| page.versions.iter().rev().find(|version| version.state == VersionState::Ready))
}

impl Shell {
    /// The right column's tab row.
    pub(super) fn ds_side_tabs(&self, cx: &mut Context<Self>) -> Div {
        let tabs = [(SideTab::Comments, "ds.comments_tab", "ds-tab-comments"), (SideTab::Layers, "ds.layers_tab", "ds-tab-layers")];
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

    /// Layers: each frame of the page as a root, newest last as on the canvas; the shown one
    /// (selected on the canvas, else chosen, else the newest ready one) open with its layers as a
    /// tree under it. Pressing a root shows that frame.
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

    /// A frame pressed (a Layers root): selected and brought into view.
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
}
