//! Import and Export on a design's page. Export opens a menu of the shown page's ready frames
//! (ticked: the one selected on the canvas, else the first, or the ones you ticked), a format
//! (PNG, JPG, SVG, PDF or HTML) and, for PNG and JPG, a size (1x, 2x, 3x). One frame saves as
//! one file, several as a zip of them; Copy as image puts one frame on the clipboard as a
//! PNG; Save the design file saves every ready frame of the design as a zip of HTML files.
//! Pictures are drawn by WebKit from the frame cleaned again (`loomfox_core::design::render`),
//! on the main thread, as WebKit needs; reading and writing files runs off it. Import picks an
//! HTML file or an image and saves it as the shown page's next frame, cleaned like a bot's
//! draft (`loomfox_core::design::transfer`). What it did, or why it failed, shows under the
//! header.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, AsyncApp, ClipboardItem, Context, Div, FontWeight, SharedString, Stateful, WeakEntity, div, prelude::*, px};
use loomfox_core::design::render::{self, Format, Scale};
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
#[derive(Hash)]
pub(in crate::shell) struct Transfer {
    /// The Export menu is open.
    pub open: bool,
    /// What Export writes, and how large a PNG or JPG is drawn.
    pub format: Format,
    pub scale: Scale,
    /// The frames ticked in it, by (page, frame), for the design it was opened on.
    pub ticked: Vec<(String, String)>,
    pub design: Option<String>,
    /// An export or import is running.
    pub busy: bool,
    /// What the last one did, and whether it failed.
    pub note: Option<(String, bool)>,
}

impl Default for Transfer {
    fn default() -> Self {
        Self {
            open: false,
            format: formats()[0],
            scale: Scale::default(),
            ticked: Vec::new(),
            design: None,
            busy: false,
            note: None,
        }
    }
}

/// The formats this system can write: pictures need WebKit (macOS), HTML works everywhere.
fn formats() -> Vec<Format> {
    Format::ALL.into_iter().filter(|format| !format.drawn() || render::SUPPORTED).collect()
}

/// A picture being drawn. Tests draw none: they get a stand-in at once, and the drawings
/// asked for are kept in [`drawn`].
enum Drawing {
    #[cfg_attr(test, allow(dead_code))]
    Real(render::Job),
    #[cfg_attr(not(test), allow(dead_code))]
    Done(Option<Result<Vec<u8>, String>>),
}

impl Drawing {
    fn start(html: &str, format: Format, scale: Scale) -> Result<Drawing, String> {
        #[cfg(not(test))]
        {
            render::Job::start(html, format, scale).map(Drawing::Real)
        }
        #[cfg(test)]
        {
            tests_drawn::DRAWN.with_borrow_mut(|drawn| drawn.push((html.to_string(), format, scale)));
            Ok(Drawing::Done(Some(tests_drawn::stand_in(format))))
        }
    }

    fn poll(&mut self) -> Option<Result<Vec<u8>, String>> {
        match self {
            Drawing::Real(job) => job.poll(),
            Drawing::Done(done) => Some(done.take().unwrap_or_else(|| Err("Drawn already.".into()))),
        }
    }
}

/// Draws each document in turn on the main thread, polling between frames.
async fn draw_all(cx: &mut AsyncApp, documents: Vec<String>, format: Format, scale: Scale) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::with_capacity(documents.len());
    for html in documents {
        let mut drawing = Drawing::start(&html, format, scale)?;
        loop {
            if let Some(done) = drawing.poll() {
                out.push(done?);
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
        }
    }
    Ok(out)
}

/// A ready frame's document as exported (cleaned again, its files inline), with what it left out.
fn documents(versions: &[design::Version]) -> Result<(Vec<String>, Vec<String>), String> {
    let mut documents = Vec::with_capacity(versions.len());
    let mut missing = Vec::new();
    for version in versions {
        let exported = transfer::export_version(version)?;
        missing.extend(exported.missing);
        documents.push(exported.html);
    }
    Ok((documents, missing))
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

/// One button of a segmented control (Format, Size), lit when it is the one chosen.
fn segment(id: SharedString, label: String, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if on { hex(FG) } else { hex(0xAAA9AD) })
        .when(on, |this| this.bg(hex(0x2A2A2D)))
        .when(!on, |this| this.hover(|style| style.text_color(hex(FG))))
        .cursor_pointer()
        .child(label)
}

/// A segmented control's frame.
fn segments() -> Div {
    div().flex().flex_none().gap(px(2.0)).p(px(3.0)).rounded(px(9.0)).bg(hex(0x141416)).border_1().border_color(hex(LINE))
}

/// A small muted label over a control: Format, Size.
fn field(label: String, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(6.0)).child(div().text_size(px(12.5)).text_color(hex(MUTED)).child(label)).child(control)
}

/// A frame as the menu names it: "A · Calmer, two columns", or "Original".
fn version_name(version: &design::Version) -> String {
    match &version.title {
        Some(title) => format!("{} · {}", version.label, design::one_line(title, 48)),
        None => version.label.clone(),
    }
}

/// The ready frames of `page` on `view`, by (page, frame).
fn ready(view: &DesignView, page: &str) -> Vec<(String, String)> {
    view.design.page(page).map(|page| page.versions.iter().filter(|version| version.state == VersionState::Ready).map(|version| (page.id.clone(), version.id.clone())).collect()).unwrap_or_default()
}

/// The note for a file saved, naming what it left out.
fn saved_note(shown: &str, missing: &[String]) -> String {
    if missing.is_empty() { t!("ds.exported", file = shown).to_string() } else { t!("ds.exported_missing", file = shown, files = missing.join(", ")).to_string() }
}

/// Ends an export: not busy any more, and says how it went.
fn finish(this: &WeakEntity<Shell>, cx: &mut AsyncApp, done: Result<String, String>) {
    let _ = this.update(cx, |this, cx| {
        this.ds.transfer.busy = false;
        this.ds.transfer.note = Some(match done {
            Ok(line) => (line, false),
            Err(error) => (error, true),
        });
        cx.notify();
    });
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

    /// Opens the Export menu on the shown page: for screenshots.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    pub(in crate::shell) fn ds_open_export(&mut self, cx: &mut Context<Self>) {
        let page = self.ds_shown(cx).and_then(|(_, _, page)| page);
        self.ds_export_open(true, page.as_deref(), cx);
    }

    /// Draws the frame Export would tick first, in the format `out`'s extension names (at
    /// `LOOMFOX_SCREENSHOT_EXPORT_SCALE`, else 2x), through the same drawing as Export, and
    /// writes it to `out`: for screenshot runs, which check the real drawing.
    #[cfg(feature = "screenshot")]
    pub(crate) fn ds_screenshot_export(&mut self, out: PathBuf, cx: &mut Context<Self>) {
        let Some((_, made, Some(page))) = self.ds_shown(cx) else { return };
        self.ds_export_open(true, Some(&page), cx);
        self.ds.transfer.open = false;
        let Some((page, version)) = self.ds.transfer.ticked.first().cloned() else { return };
        let Some(found) = made.page(&page).and_then(|page| page.version(&version)).cloned() else { return };
        let format = Format::of_path(&out).filter(|format| format.drawn()).unwrap_or_default();
        let scale = std::env::var("LOOMFOX_SCREENSHOT_EXPORT_SCALE").ok().and_then(|n| n.parse().ok()).and_then(Scale::new).unwrap_or_default();
        self.ds.transfer.busy = true;
        cx.spawn(async move |this, cx| {
            let shown = file_name(&out);
            let done = async {
                let (docs, missing) = cx.background_executor().spawn(async move { documents(std::slice::from_ref(&found)) }).await?;
                let bytes = draw_all(cx, docs, format, scale).await?.pop().ok_or("Nothing was drawn.")?;
                loomfox_core::write_atomic(&out, &bytes).map_err(|error| error.to_string())?;
                Ok::<_, String>(missing)
            }
            .await;
            eprintln!("loomfox: export {}", match &done { Ok(_) => format!("saved {shown}"), Err(error) => format!("failed: {error}") });
            finish(&this, cx, done.map(|missing| saved_note(&shown, &missing)));
        })
        .detach();
    }

    /// Opens or closes the Export menu; opening ticks the page's chosen frame, else the one
    /// selected, else its first ready one.
    fn ds_export_open(&mut self, open: bool, page: Option<&str>, cx: &mut Context<Self>) {
        let state = &mut self.ds.transfer;
        state.open = open;
        if open {
            let shown = self.ds_shown(cx);
            let selected = self.ds.selection.as_ref().map(|selection| selection.version.clone());
            // The frame chosen for the page, else the one selected, else the first ready one.
            let chosen = shown.as_ref().zip(page).and_then(|((_, made, _), page)| {
                let company = self.current_company()?;
                company.designs.iter().find(|view| view.design.id == made.id)?.picked.get(page).cloned()
            });
            let first = shown.as_ref().and_then(|(_, made, _)| page.and_then(|page| made.page(page))).and_then(|page| {
                let ready = |version: &&design::Version| version.state == VersionState::Ready;
                let named = |id: &Option<String>| page.versions.iter().filter(ready).find(|version| Some(&version.id) == id.as_ref());
                named(&chosen).or_else(|| named(&selected)).or_else(|| page.versions.iter().find(ready)).map(|version| (page.id.clone(), version.id.clone()))
            });
            let state = &mut self.ds.transfer;
            state.design = shown.map(|(_, made, _)| made.id);
            state.ticked = first.into_iter().collect();
            state.note = None;
        }
        cx.notify();
    }

    fn ds_export_menu(&self, view: &DesignView, page: Option<&design::Page>, cx: &mut Context<Self>) -> AnyElement {
        let ticked = &self.ds.transfer.ticked;
        let selected = self.ds.selection.as_ref().map(|selection| selection.version.clone());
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
                .when(selected.as_deref() == Some(version.id.as_str()), |this| this.child(div().ml_auto().flex_none().text_size(px(12.5)).text_color(hex(MUTED)).child(t!("ds.export_selected").to_string())))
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
        let (format, scale) = (self.ds.transfer.format, self.ds.transfer.scale);
        let go = pill("ds-export-go", crate::i18n::count(count, "ds.export_files"), count > 0 && !busy).when(count > 0 && !busy, |this| this.on_click(cx.listener(|this, _, _, cx| this.ds_export_ticked(cx))));
        let mut format_row = segments();
        for each in formats() {
            let id = SharedString::from(format!("ds-export-format-{}", each.ext()));
            let button = segment(id.clone(), each.label().into(), each == format).on_click(cx.listener(move |this, _, _, cx| {
                this.ds.transfer.format = each;
                cx.notify();
            }));
            format_row = format_row.child(probed(id, button));
        }
        let mut size_row = segments();
        for each in Scale::ALL {
            let id = SharedString::from(format!("ds-export-scale-{}", each.get()));
            let button = segment(id.clone(), each.label(), each == scale).on_click(cx.listener(move |this, _, _, cx| {
                this.ds.transfer.scale = each;
                cx.notify();
            }));
            size_row = size_row.child(probed(id, button));
        }
        // Copy as image puts one picture on the clipboard, so it needs exactly one frame.
        let can_copy = count == 1 && !busy;
        let copy = render::SUPPORTED.then(|| {
            probed(
                "ds-export-copy",
                header_button("ds-export-copy", t!("ds.copy_as_image").into(), false)
                    .h(px(34.0))
                    .when(!can_copy, |this| this.opacity(0.4).cursor_default())
                    .when(can_copy, |this| this.on_click(cx.listener(|this, _, _, cx| this.ds_copy_image(cx)))),
            )
        });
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
            .when(formats().len() > 1, |this| this.child(field(t!("ds.export_format").into(), probed("ds-export-formats", format_row))))
            .when(format.scaled(), |this| this.child(field(t!("ds.export_size").into(), probed("ds-export-sizes", size_row))))
            .child(div().flex().justify_end().gap(px(8.0)).children(copy).child(probed("ds-export-go", go)))
            .when(has_ready, |this| this.child(div().border_t_1().border_color(hex(0x232326)).pt(px(10.0)).flex().flex_col().child(probed("ds-export-design", whole))))
            .into_any_element()
    }

    /// Exports the ticked frames in the chosen format: one as one file, several as a zip.
    fn ds_export_ticked(&mut self, cx: &mut Context<Self>) {
        let Some((_, made, Some(page))) = self.ds_shown(cx) else { return };
        let ticked: Vec<(String, String)> = self.ds.transfer.ticked.iter().filter(|(each, _)| *each == page).cloned().collect();
        let (format, scale) = (self.ds.transfer.format, self.ds.transfer.scale);
        if format.drawn() {
            let versions: Vec<design::Version> = ticked.iter().filter_map(|(page, version)| made.page(page).and_then(|page| page.version(version)).cloned()).collect();
            let name = match ticked.as_slice() {
                [] => return,
                [(page, version)] => render::file_name(&made, page, version, format, scale),
                _ => render::zip_name(&made, &page, format),
            };
            let paths: Vec<String> = ticked.iter().map(|(page, version)| render::zip_path(&made, page, version, format, scale)).collect();
            self.ds_save_drawn(name, versions, paths, format, scale, cx);
            return;
        }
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

    /// Asks where to save `name`, then draws `frames` as `format` and writes them there: one
    /// as the file itself, several as a zip with each at its path in `paths`.
    fn ds_save_drawn(&mut self, name: String, versions: Vec<design::Version>, paths: Vec<String>, format: Format, scale: Scale, cx: &mut Context<Self>) {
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
            let done = async {
                let (docs, missing) = cx.background_executor().spawn(async move { documents(&versions) }).await?;
                let drawn = draw_all(cx, docs, format, scale).await?;
                cx.background_executor()
                    .spawn(async move {
                        let bytes = match drawn.as_slice() {
                            [one] => one.clone(),
                            _ => transfer::zip(&paths.into_iter().zip(drawn).collect::<Vec<_>>()),
                        };
                        loomfox_core::write_atomic(&out, &bytes).map_err(|error| format!("Couldn't write {}: {error}", out.display()))
                    })
                    .await?;
                Ok::<_, String>(missing)
            }
            .await;
            finish(&this, cx, done.map(|missing| saved_note(&shown, &missing)));
        })
        .detach();
    }

    /// Copy as image: the one ticked frame as a PNG on the clipboard, at the size chosen (2x
    /// when the format has none).
    fn ds_copy_image(&mut self, cx: &mut Context<Self>) {
        let Some((_, made, Some(page))) = self.ds_shown(cx) else { return };
        let ticked: Vec<&(String, String)> = self.ds.transfer.ticked.iter().filter(|(each, _)| *each == page).collect();
        let [(page, version)] = ticked.as_slice() else { return };
        let Some(found) = made.page(page).and_then(|page| page.version(version)).cloned() else { return };
        let scale = if self.ds.transfer.format.scaled() { self.ds.transfer.scale } else { Scale::default() };
        let label = found.label.clone();
        self.ds.transfer.open = false;
        self.ds.transfer.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = async {
                let (docs, missing) = cx.background_executor().spawn(async move { documents(std::slice::from_ref(&found)) }).await?;
                let png = draw_all(cx, docs, Format::Png, scale).await?.pop().ok_or("Nothing was drawn.")?;
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png))));
                let mut line = t!("ds.copied_image", version = label).to_string();
                if !missing.is_empty() {
                    line.push(' ');
                    line.push_str(&t!("ds.copied_missing", files = missing.join(", ")));
                }
                Ok::<_, String>(line)
            }
            .await;
            finish(&this, cx, done);
        })
        .detach();
    }

    /// Save the design file: every ready frame of the design, as a zip.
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

    /// Import: picks a file and saves it as the shown page's next frame.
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

#[cfg(test)]
pub(super) mod tests_drawn {
    use std::cell::RefCell;

    use loomfox_core::design::render::{Format, Scale};

    thread_local! {
        /// Every picture asked for: the document, its format and its size.
        pub static DRAWN: RefCell<Vec<(String, Format, Scale)>> = const { RefCell::new(Vec::new()) };
    }

    /// What a test's drawing gives: the format's first bytes.
    pub fn stand_in(format: Format) -> Result<Vec<u8>, String> {
        Ok(match format {
            Format::Png => b"\x89PNG\r\n\x1a\nstand-in".to_vec(),
            Format::Jpg => vec![0xFF, 0xD8, 0xFF, 0xE0],
            Format::Pdf => b"%PDF-1.3 stand-in".to_vec(),
            Format::Svg => b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
            Format::Html => return Err("HTML is never drawn".into()),
        })
    }

    /// The drawings asked for since the last call.
    pub fn take() -> Vec<(String, Format, Scale)> {
        DRAWN.with_borrow_mut(std::mem::take)
    }
}
