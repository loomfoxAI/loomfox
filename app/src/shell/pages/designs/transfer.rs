//! Import and Export on a design's page. Export opens a menu of the shown page's ready versions
//! (ticked: the first, or the ones you ticked): one version saves as a self-contained HTML
//! file, several as a zip of them, and Save the design file saves every ready version of the
//! design as a zip. Import picks an HTML file or an image and saves it as the shown page's
//! next version, cleaned like a bot's draft (`loomfox_core::design::transfer`). File work runs
//! off the UI thread; what it did, or why it failed, shows under the header.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px};
use loomfox_core::design::{self, VersionState, transfer};

use super::{FG, LINE, MUTED, ORANGE, hex};
use crate::data::DesignView;
use crate::shell::Shell;
use crate::shell::pages::onboarding::probed;
use crate::shell::templates::companies::probed_wide;
use crate::tokens::icons::{CHECK, icon};
use crate::tokens::theme::Theme;
use crate::ui::popover::{Align, Popover, Side};

/// Import and Export's state on a design's page.
#[derive(Default, Hash)]
pub(in crate::shell) struct Transfer {
    /// The Export menu is open.
    pub open: bool,
    /// The versions ticked in it, by (page, version), for the design it was opened on.
    pub ticked: Vec<(String, String)>,
    pub design: Option<String>,
    /// An export or import is running.
    pub busy: bool,
    /// What the last one did, and whether it failed.
    pub note: Option<(String, bool)>,
}

/// Where a save dialog starts: Downloads, else home.
fn start_dir() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

/// A file's name as shown in a note.
fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// The header's round outline buttons (Import, Export), lit while their menu is open.
fn header_button(id: &'static str, label: String, lit: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(30.0))
        .px(px(11.0))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(if lit { hex(0x4A4A4E) } else { hex(LINE) })
        .when(lit, |this| this.bg(hex(0x2A2A2E)))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hex(FG))
        .cursor_pointer()
        .hover(|style| style.bg(hex(0x2A2A2E)))
        .child(label)
}

/// A light, round button: Export N files.
fn pill(id: &'static str, label: String, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(34.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .rounded_full()
        .bg(hex(FG))
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hex(0x0B0B0C))
        .when(enabled, |this| this.cursor_pointer().hover(|style| style.opacity(0.9)))
        .when(!enabled, |this| this.opacity(0.4))
        .child(label)
}

/// A version as the menu names it: "A · Calmer, two columns", or "Original".
fn version_name(version: &design::Version) -> String {
    match &version.title {
        Some(title) => format!("{} · {}", version.label, design::one_line(title, 48)),
        None => version.label.clone(),
    }
}

/// The ready versions of `page` on `view`, by (page, version).
fn ready(view: &DesignView, page: &str) -> Vec<(String, String)> {
    view.design.page(page).map(|page| page.versions.iter().filter(|version| version.state == VersionState::Ready).map(|version| (page.id.clone(), version.id.clone())).collect()).unwrap_or_default()
}

impl Shell {
    /// The design shown (its page, or its Design tab in front) and the page shown of it.
    fn ds_shown(&self, cx: &gpui::App) -> Option<(PathBuf, design::Design, Option<String>)> {
        let company = self.current_company()?;
        let id = self.shown_design_id(cx)?;
        let view = company.designs.iter().find(|view| view.design.id == id)?;
        let page = super::shown_page(view, self.ds.page.as_deref()).map(|page| page.id.clone());
        Some((company.path.clone(), view.design.clone(), page))
    }

    /// Import and Export, for the header of a design's page.
    pub(super) fn ds_transfer_buttons(&self, view: &DesignView, page: Option<&design::Page>, cx: &mut Context<Self>) -> AnyElement {
        let import = probed("ds-import", header_button("ds-import", t!("ds.import").into(), false).on_click(cx.listener(|this, _, _, cx| this.ds_import(cx))));
        let open = self.ds.transfer.open && self.ds.transfer.design.as_deref() == Some(view.design.id.as_str());
        let trigger = probed("ds-export", header_button("ds-export", t!("ds.export").into(), open));
        let page_id = page.map(|page| page.id.clone());
        let export = Popover::new("ds-export-menu", open)
            .side(Side::Bottom)
            .align(Align::End)
            .width(px(320.0))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.ds_export_open(*open, page_id.as_deref(), cx);
            }))
            .trigger(trigger)
            .when(open, |this| this.child(self.ds_export_menu(view, page, cx)));
        div().flex_none().flex().items_center().gap(px(8.0)).child(import).child(export).into_any_element()
    }

    /// What the last import or export did, under the header.
    pub(super) fn ds_transfer_note(&self, view: &DesignView, theme: &Theme) -> Option<AnyElement> {
        let (text, failed) = self.ds.transfer.note.clone()?;
        if self.ds.transfer.design.as_deref() != Some(view.design.id.as_str()) {
            return None;
        }
        Some(probed_wide("ds-transfer-note", div().px(px(super::PAGE_X)).py(px(8.0)).text_size(px(13.0)).text_color(if failed { theme.destructive } else { hex(MUTED) }).child(text)))
    }

    /// Opens or closes the Export menu; opening ticks the shown page's first ready version.
    fn ds_export_open(&mut self, open: bool, page: Option<&str>, cx: &mut Context<Self>) {
        let state = &mut self.ds.transfer;
        state.open = open;
        if open {
            let shown = self.ds_shown(cx);
            let first = shown.as_ref().and_then(|(_, made, _)| page.and_then(|page| made.page(page))).and_then(|page| page.versions.iter().find(|version| version.state == VersionState::Ready).map(|version| (page.id.clone(), version.id.clone())));
            let state = &mut self.ds.transfer;
            state.design = shown.map(|(_, made, _)| made.id);
            state.ticked = first.into_iter().collect();
            state.note = None;
        }
        cx.notify();
    }

    fn ds_export_menu(&self, view: &DesignView, page: Option<&design::Page>, cx: &mut Context<Self>) -> AnyElement {
        let ticked = &self.ds.transfer.ticked;
        let mut rows = div().flex().flex_col().gap(px(7.0));
        let versions: Vec<&design::Version> = page.map(|page| page.versions.iter().filter(|version| version.state == VersionState::Ready).collect()).unwrap_or_default();
        for (ix, version) in versions.iter().enumerate() {
            let key = (page.map(|page| page.id.clone()).unwrap_or_default(), version.id.clone());
            let on = ticked.contains(&key);
            let mark = div()
                .size(px(16.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .when(on, |this| this.bg(hex(ORANGE)).child(icon(CHECK).size(px(12.0)).text_color(hex(0x160C04))))
                .when(!on, |this| this.border_1().border_color(hex(0x4A4A4E)));
            let row = div()
                .id(("ds-export-version", ix))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(9.0))
                .text_size(px(13.5))
                .text_color(hex(0xE8E7EA))
                .cursor_pointer()
                .child(mark)
                .child(div().min_w_0().truncate().child(version_name(version)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ticked = &mut this.ds.transfer.ticked;
                    match ticked.iter().position(|each| *each == key) {
                        Some(at) => {
                            ticked.remove(at);
                        },
                        None => ticked.push(key.clone()),
                    }
                    cx.notify();
                }));
            rows = rows.child(probed(format!("ds-export-version-{ix}"), row));
        }
        if versions.is_empty() {
            rows = rows.child(probed_wide("ds-export-none", div().w_full().text_size(px(13.0)).text_color(hex(MUTED)).child(t!("ds.export_none").to_string())));
        }
        let count = ticked.iter().filter(|(page_id, version)| page.is_some_and(|page| page.id == *page_id) && versions.iter().any(|each| each.id == *version)).count();
        let busy = self.ds.transfer.busy;
        let go = pill("ds-export-go", crate::i18n::count(count, "ds.export_files"), count > 0 && !busy).when(count > 0 && !busy, |this| this.on_click(cx.listener(|this, _, _, cx| this.ds_export_ticked(cx))));
        let whole = div()
            .id("ds-export-design")
            .flex_1()
            .text_size(px(13.5))
            .text_color(hex(0xE8E7EA))
            .cursor_pointer()
            .hover(|style| style.text_color(hex(FG)).underline())
            .child(t!("ds.save_design_file").to_string())
            .on_click(cx.listener(|this, _, _, cx| this.ds_export_design(cx)));
        let has_ready = view.design.pages.iter().any(|page| !ready(view, &page.id).is_empty());
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(hex(FG)).child(t!("ds.export").to_string()))
            .child(rows)
            .child(div().flex().justify_end().child(probed("ds-export-go", go)))
            .when(has_ready, |this| this.child(div().border_t_1().border_color(hex(0x232326)).pt(px(10.0)).flex().flex_col().child(probed("ds-export-design", whole))))
            .into_any_element()
    }

    /// Exports the ticked versions: one as an HTML file, several as a zip.
    fn ds_export_ticked(&mut self, cx: &mut Context<Self>) {
        let Some((_, made, Some(page))) = self.ds_shown(cx) else { return };
        let ticked: Vec<(String, String)> = self.ds.transfer.ticked.iter().filter(|(each, _)| *each == page).cloned().collect();
        match ticked.as_slice() {
            [] => {},
            [(page, version)] => {
                let name = transfer::html_name(&made, page, version);
                let Some(found) = made.page(page).and_then(|page| page.version(version)).cloned() else { return };
                self.ds_save_as(name, cx, move |out| transfer::export_version_to(&found, out).map(|done| done.missing));
            },
            many => {
                let name = format!("{}-{page}.zip", made.id);
                let only = many.to_vec();
                self.ds_save_as(name, cx, move |out| transfer::export_design_to(&made, Some(&only), out).map(|done| done.missing));
            },
        }
    }

    /// Save the design file: every ready version of the design, as a zip.
    fn ds_export_design(&mut self, cx: &mut Context<Self>) {
        let Some((_, made, _)) = self.ds_shown(cx) else { return };
        let name = transfer::zip_name(&made);
        self.ds_save_as(name, cx, move |out| transfer::export_design_to(&made, None, out).map(|done| done.missing));
    }

    /// Asks where to save `name`, then runs `write` there off the UI thread and says how it went.
    fn ds_save_as(&mut self, name: String, cx: &mut Context<Self>, write: impl FnOnce(&Path) -> Result<Vec<String>, String> + Send + 'static) {
        let design = self.ds.transfer.design.clone();
        self.ds.transfer.open = false;
        cx.notify();
        let chosen = cx.prompt_for_new_path(&start_dir(), Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(out))) = chosen.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.ds.transfer.busy = true;
                this.ds.transfer.design = design;
                cx.notify();
            });
            let shown = file_name(&out);
            let done = cx.background_executor().spawn(async move { write(&out) }).await;
            let _ = this.update(cx, |this, cx| {
                this.ds.transfer.busy = false;
                this.ds.transfer.note = Some(match done {
                    Ok(missing) if missing.is_empty() => (t!("ds.exported", file = shown).to_string(), false),
                    Ok(missing) => (t!("ds.exported_missing", file = shown, files = missing.join(", ")).to_string(), false),
                    Err(error) => (error, true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Import: picks a file and saves it as the shown page's next version.
    pub(in crate::shell) fn ds_import(&mut self, cx: &mut Context<Self>) {
        let Some((company, made, page)) = self.ds_shown(cx) else { return };
        self.ds.transfer.design = Some(made.id.clone());
        let Some(page) = page else {
            self.ds.transfer.note = Some((t!("ds.import_no_page").into(), true));
            cx.notify();
            return;
        };
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(SharedString::from(t!("ds.import").to_string())) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(file) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                this.ds.transfer.busy = true;
                cx.notify();
            });
            let shown = file_name(&file);
            let id = made.id.clone();
            let done = cx.background_executor().spawn(async move { transfer::import_file(&company, &id, &page, &file).map(|saved| { let missing = transfer::missing_assets(&saved.version); (saved, missing) }) }).await;
            let _ = this.update(cx, |this, cx| {
                this.ds.transfer.busy = false;
                this.ds.transfer.note = Some(match done {
                    Ok((saved, missing)) => {
                        let mut line = if saved.removed.is_empty() {
                            t!("ds.imported_as", file = shown, version = saved.version.label.clone()).to_string()
                        } else {
                            t!("ds.imported_removed", file = shown, version = saved.version.label.clone(), removed = saved.removed.join(", ")).to_string()
                        };
                        if !missing.is_empty() {
                            line.push(' ');
                            line.push_str(&t!("ds.imported_missing", files = missing.join(", ")));
                        }
                        (line, !missing.is_empty())
                    },
                    Err(error) => (error, true),
                });
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
