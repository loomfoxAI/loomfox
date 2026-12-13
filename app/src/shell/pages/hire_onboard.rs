//! Hire a bot, the short way: "What's your goal?" (a template from the loomfoxAI/bots list, or a
//! blank bot), then "Make it yours" (a face and a name). A dialog over the Hire page; every way to
//! hire a bot opens it, and so does the page's "Browse templates". Hiring here writes the bot
//! through the Hire page's own path, with the template applied; "Customize everything" lands on
//! that page instead, filled in.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    AnyElement, Context, Entity, ExternalPaths, FontWeight, Hsla, Image, ImageFormat, ObjectFit, Subscription,
    Window, div, img, prelude::*, px, rgb,
};
use loomfox_core::bots::{self, Template};

use crate::shell::Shell;
use crate::shell::molecules::portraits::{Choice, SAMPLES, sample_image};
use crate::shell::pages::onboarding::{pill_button, probed};
use crate::tokens::brand;
use crate::tokens::fonts;
use crate::tokens::icons::{self, ARROW_UP_FROM_LINE, PLUS, ROTATE_CW, SEARCH, SHUFFLE, icon};
use crate::tokens::theme::Theme;
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::tooltip::Tooltip;

/// The paper the sample foxes are drawn on, and the tints it can be swapped for: the first is
/// the art as drawn.
pub(in crate::shell) const TINTS: [(&str, u32); 10] = [
    ("Paper", 0xF4EAD8),
    ("Apricot", 0xFFC28C),
    ("Butter", 0xF3E2A0),
    ("Sage", 0xC3DDB4),
    ("Mint", 0xADE0D2),
    ("Sky", 0xB7D3EA),
    ("Lilac", 0xD3C6F0),
    ("Rose", 0xF3BDCB),
    ("Sand", 0xE3CBA8),
    ("Stone", 0xC9C7C2),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Step {
    Goal,
    Face,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum FaceTab {
    Foxes,
    Monogram,
    Upload,
}

/// The dialog's state, beside the Hire page's ([`super::hire_page::HireUi`]).
pub(in crate::shell) struct OnboardUi {
    /// The step shown; None: the dialog is closed.
    pub step: Option<Step>,
    pub search: Entity<TextInput>,
    /// The name on "Make it yours", copied to the Hire page's on Hire.
    pub name: Entity<TextInput>,
    /// The template picked, by id; None: Start from scratch.
    pub pick: Option<String>,
    pub tab: FaceTab,
    pub fox: usize,
    /// The monogram's lettering, an index into [`MONO_STYLES`].
    pub mono: usize,
    pub tint: usize,
    /// Opened to hire (not from the page's "Browse templates"): Escape on the first step drops
    /// the hire, back where it started, rather than showing the page.
    pub cancels: bool,
    _subscriptions: Vec<Subscription>,
}

impl OnboardUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx).bare().font_size(px(15.0)).placeholder("Search templates"));
        let name = cx.new(|cx| TextInput::new(cx).bare().font_size(px(24.0)).placeholder("Name"));
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&search, |this: &mut Shell, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                // When the search hides the pick, the first match is picked, so Return takes it.
                let rows = this.onboard_rows(cx);
                let pick = this.hire.onboard.pick.clone();
                if !rows.iter().any(|row| row.map(|t| t.id.clone()) == pick)
                    && let Some(first) = rows.first()
                {
                    this.hire.onboard.pick = first.map(|t| t.id.clone());
                }
                cx.notify();
            }
        }));
        subscriptions.push(cx.subscribe(&name, |_: &mut Shell, _, event: &InputEvent, cx| {
            if let InputEvent::Change(_) = event {
                cx.notify();
            }
        }));
        Self {
            step: None,
            search,
            name,
            pick: bots::templates().first().map(|t| t.id.clone()),
            tab: FaceTab::Foxes,
            fox: 0,
            mono: 0,
            tint: 0,
            cancels: false,
            _subscriptions: subscriptions,
        }
    }
}

/// `#RRGGBB` as a color (the list's checks make it one).
fn color(hex: &str) -> Hsla {
    rgb(u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x303032)).into()
}

/// The template's icon, by its name in the list.
pub(in crate::shell) fn template_icon(name: &str) -> &'static [u8] {
    match name {
        "code" => icons::CODE,
        "flask" => icons::FLASK_CONICAL,
        "wrench" => icons::WRENCH,
        "shield" => icons::SHIELD,
        "scissors" => icons::SCISSORS,
        "route" => icons::ROUTE,
        "gauge" => icons::GAUGE,
        "blocks" => icons::BLOCKS,
        "buoy" => icons::LIFE_BUOY,
        "pr" => icons::GIT_PULL_REQUEST,
        "book" => icons::BOOK_OPEN,
        "scope" => icons::TELESCOPE,
        "palette" => icons::PALETTE,
        "list" => icons::LIST_CHECKS,
        "phone" => icons::SMARTPHONE,
        "chart" => icons::CHART_PIE,
        "globe" => icons::GLOBE,
        "mail" => icons::MAIL,
        "terminal" => icons::TERMINAL,
        _ => icons::BOT,
    }
}

/// A template's icon on its tile.
pub(in crate::shell) fn template_tile(t: &Template, size: f32) -> gpui::Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.26))
        .bg(color(&t.tile))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(template_icon(&t.icon)).size(px(size * 0.5)).text_color(color(&t.ink)))
}

/// A tinted sample: the image shown, and its PNG.
type Tinted = (Arc<Image>, Vec<u8>);

/// Sample foxes on another tint: the image, and its PNG to save as the portrait. Shared across
/// threads so a tint is made once, off the UI thread, and every view reads the same image.
static TINTED: Mutex<Option<HashMap<(usize, usize), Tinted>>> = Mutex::new(None);

fn cached_tint(fox: usize, tint: usize) -> Option<Tinted> {
    TINTED.lock().ok()?.as_ref()?.get(&(fox, tint)).cloned()
}

/// Sample `fox` with its paper swapped for tint `tint`: each channel scaled so the paper becomes
/// the tint and the ink stays dark. Tint 0 is the art as drawn. Made on the first ask, then kept.
pub(in crate::shell) fn tinted(fox: usize, tint: usize) -> Tinted {
    if tint == 0 {
        return (sample_image(fox), SAMPLES[fox].to_vec());
    }
    if let Some(made) = cached_tint(fox, tint) {
        return made;
    }
    // Made outside the lock: two threads may both make it, and the first one stored wins.
    let bytes = tint_png(SAMPLES[fox], TINTS[0].1, TINTS[tint].1).unwrap_or_else(|| SAMPLES[fox].to_vec());
    let made = (Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone())), bytes);
    TINTED.lock().map(|mut cache| cache.get_or_insert_with(HashMap::new).entry((fox, tint)).or_insert(made).clone()).unwrap_or_else(|_| {
        let bytes = SAMPLES[fox].to_vec();
        (Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone())), bytes)
    })
}

/// The PNG of sample `fox` on tint `tint`: what a portrait file holds. Safe off the UI thread
/// (it touches no thread-local image).
pub(in crate::shell) fn tinted_png(fox: usize, tint: usize) -> Vec<u8> {
    if tint == 0 {
        return SAMPLES[fox].to_vec();
    }
    if let Some((_, bytes)) = cached_tint(fox, tint) {
        return bytes;
    }
    let bytes = tint_png(SAMPLES[fox], TINTS[0].1, TINTS[tint].1).unwrap_or_else(|| SAMPLES[fox].to_vec());
    let made = (Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone())), bytes.clone());
    if let Ok(mut cache) = TINTED.lock() {
        cache.get_or_insert_with(HashMap::new).entry((fox, tint)).or_insert(made);
    }
    bytes
}

/// What a thumbnail of sample `fox` on tint `tint` shows right now, never waiting for the tint:
/// the tinted image once made ([`warm_tint`]), else the art as drawn.
pub(in crate::shell) fn tint_thumb(fox: usize, tint: usize) -> Arc<Image> {
    if tint == 0 {
        return sample_image(fox);
    }
    cached_tint(fox, tint).map(|(image, _)| image).unwrap_or_else(|| sample_image(fox))
}

/// Every sample's PNG on tint `tint` is made. Heavy: run it on the background executor.
pub(in crate::shell) fn warm_tint(tint: usize) {
    static WARMING: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    // A click on the same tint again while it is being made waits for the first, not a second pass.
    if let Ok(mut warming) = WARMING.lock() {
        if warming.contains(&tint) {
            return;
        }
        warming.push(tint);
    }
    for fox in 0..SAMPLES.len() {
        tinted_png(fox, tint);
    }
    if let Ok(mut warming) = WARMING.lock() {
        warming.retain(|each| *each != tint);
    }
}

/// Whether every sample is made on tint `tint`.
pub(in crate::shell) fn tint_warm(tint: usize) -> bool {
    tint == 0 || (0..SAMPLES.len()).all(|fox| cached_tint(fox, tint).is_some())
}

fn tint_png(png: &[u8], paper: u32, tint: u32) -> Option<Vec<u8>> {
    let mut image = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    let channel = |value: u32, shift: u32| ((value >> shift) & 0xff) as f32;
    let scale = [16, 8, 0].map(|shift| channel(tint, shift) / channel(paper, shift).max(1.0));
    for pixel in image.pixels_mut() {
        for (ix, factor) in scale.iter().enumerate() {
            pixel.0[ix] = (f32::from(pixel.0[ix]) * factor).round().clamp(0.0, 255.0) as u8;
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// How a monogram's initials are set: family, weight, size and letter spacing (both in ems of
/// the tile), and whether they are inverted: the color on ink. Only bundled fonts, so the saved portrait is
/// the one picked on every machine.
pub(in crate::shell) const MONO_STYLES: [(&str, u16, f32, f32, bool); 4] = [
    ("Inter", 600, 0.42, -0.04, false),
    ("Inter", 400, 0.34, 0.08, false),
    ("JetBrains Mono", 500, 0.3, 0.0, false),
    ("Inter", 600, 0.42, -0.02, true),
];

/// The monogram's ink, dark on every tint.
const MONO_INK: u32 = 0x1A1410;
/// A monogram portrait's side, in pixels.
const MONO_SIDE: u32 = 256;

/// Up to two initials from `name`, a word's first letter each, uppercased; `?` when it has none.
pub(in crate::shell) fn initials(name: &str) -> String {
    let letters: String =
        name.split_whitespace().filter_map(|word| word.chars().next()).take(2).flat_map(char::to_uppercase).collect();
    if letters.is_empty() { "?".into() } else { letters }
}

/// `text` safe inside an SVG element: names are typed by people.
fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// `initials` in style `style` on tint `tint`, as a PNG: what the bot's portrait file will be.
fn monogram_png(initials: &str, style: usize, tint: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for bytes in fonts::BUNDLED {
            db.load_font_data(bytes.to_vec());
        }
        Arc::new(db)
    });
    let (family, weight, size, spacing, inverted) = MONO_STYLES[style % MONO_STYLES.len()];
    let side = MONO_SIDE as f32;
    let size = side * size;
    let spacing = size * spacing;
    // Centered on the cap height (about 0.73em in both families); the spacing trails the last
    // letter, so the run starts half of it right.
    let (x, y) = (side / 2.0 + spacing / 2.0, side / 2.0 + size * 0.365);
    let (ground, ink) = if inverted { (MONO_INK, tint) } else { (tint, MONO_INK) };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}"><rect width="{side}" height="{side}" fill="#{ground:06X}"/><text x="{x}" y="{y}" text-anchor="middle" font-family="{family}" font-weight="{weight}" font-size="{size}" letter-spacing="{spacing}" fill="#{ink:06X}">{}</text></svg>"##,
        escape_xml(initials)
    );
    let options = usvg::Options { fontdb: fonts.clone(), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(&svg, &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(MONO_SIDE, MONO_SIDE)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    // The tile is opaque, so its premultiplied pixels are its plain ones.
    let image = image::RgbaImage::from_raw(MONO_SIDE, MONO_SIDE, pixmap.take())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

thread_local! {
    /// Monograms drawn so far, by initials, style and tint.
    static MONOGRAMS: RefCell<HashMap<(String, usize, usize), Option<Tinted>>> = RefCell::new(HashMap::new());
}

/// The monogram for `name` in style `style` on tint `tint`: the image shown, and its PNG.
pub(in crate::shell) fn monogram(name: &str, style: usize, tint: usize) -> Option<Tinted> {
    let letters = initials(name);
    MONOGRAMS.with(|cache| {
        cache
            .borrow_mut()
            .entry((letters.clone(), style, tint))
            .or_insert_with(|| {
                monogram_png(&letters, style, TINTS[tint % TINTS.len()].1)
                    .map(|bytes| (Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone())), bytes))
            })
            .clone()
    })
}

/// The four corner screws on the preview panel, as in the design.
/// "Asks you before merging into its base branch and spending past a limit.": the template's asks, in the
/// labels Bot settings shows. None when it asks nothing.
fn asks_line(keys: &[String]) -> Option<String> {
    let labels: Vec<String> = keys
        .iter()
        .filter_map(|key| loomfox_core::worker::ASK_BEFORE.iter().find(|(id, _)| id == key).map(|(_, label)| label.to_lowercase()))
        .collect();
    (!labels.is_empty()).then(|| format!("Asks you before {}.", crate::shell::templates::companies::and_list(&labels)))
}

fn screws() -> impl Iterator<Item = gpui::Div> {
    [(true, true), (false, true), (true, false), (false, false)].into_iter().map(|(left, top)| {
        let screw = div().absolute().size(px(10.0)).rounded_full().bg(gpui::rgb(0x232326));
        let screw = if left { screw.left(px(18.0)) } else { screw.right(px(18.0)) };
        if top { screw.top(px(18.0)) } else { screw.bottom(px(18.0)) }
    })
}

/// "● ● Step 1 of 2".
fn steps(n: usize, theme: &Theme) -> AnyElement {
    let dot = |on: bool| div().h(px(6.0)).w(px(if on { 18.0 } else { 6.0 })).rounded_full().bg(if on { brand::fox_orange() } else { gpui::rgb(0x3a3a3d).into() });
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(dot(n == 1))
        .child(dot(n == 2))
        .child(div().ml(px(6.0)).text_xs().text_color(theme.muted_foreground).child(format!("Step {n} of 2")))
        .into_any_element()
}

/// A text button: muted, underlined on hover.
fn link(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .text_sm()
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(|style| style.text_color(gpui::rgb(0xF6F5F4)))
        .child(label)
}

/// A ghost pill, beside the chalk one.
fn ghost(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_5()
        .py(px(9.0))
        .rounded_full()
        .border_1()
        .border_color(gpui::rgb(0x3a3a3d))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|style| style.border_color(gpui::rgb(0x6f6e72)))
        .child(label)
}

/// A skill chip: a preset with an orange dot, a library skill dashed.
fn chip(name: &str, preset: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .border_1()
        .border_color(gpui::rgb(0x3a3a3d))
        .when(!preset, |this| this.border_dashed().text_color(gpui::rgb(0xAAA9AD)))
        .text_xs()
        .when(preset, |this| this.child(div().size(px(6.0)).rounded_full().bg(brand::fox_orange())))
        .child(name.to_string())
}

impl Shell {
    /// Opens the dialog on its first step, over the Hire page.
    pub(in crate::shell) fn open_onboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ui = &mut self.hire.onboard;
        ui.step = Some(Step::Goal);
        ui.cancels = false;
        ui.search.update(cx, |input, cx| input.set_text("", window, cx));
        if ui.pick.as_deref().and_then(bots::template).is_none() {
            ui.pick = bots::templates().first().map(|t| t.id.clone());
        }
        let handle = gpui::Focusable::focus_handle(self.hire.onboard.search.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn close_onboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hire.onboard.step = None;
        let handle = gpui::Focusable::focus_handle(self.hire.brief.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The rows the search leaves: None is Start from scratch, first when it matches.
    fn onboard_rows(&self, cx: &gpui::App) -> Vec<Option<&'static Template>> {
        let query = self.hire.onboard.search.read(cx).text().trim().to_lowercase();
        let mut rows: Vec<Option<&'static Template>> = Vec::new();
        if query.is_empty() || "start from scratch blank".contains(&query) {
            rows.push(None);
        }
        rows.extend(
            bots::templates()
                .iter()
                .filter(|t| {
                    query.is_empty()
                        || [&t.name, &t.tagline, &t.about, &t.role].iter().any(|text| text.to_lowercase().contains(&query))
                        || t.skills.iter().any(|skill| skill.contains(&query))
                })
                .map(Some),
        );
        rows
    }

    /// The template picked on the first step, if one is.
    fn onboard_template(&self) -> Option<&'static Template> {
        self.hire.onboard.pick.as_deref().and_then(bots::template)
    }

    /// Up and down move the pick through the rows shown.
    fn onboard_move(&mut self, by: isize, cx: &mut Context<Self>) {
        let rows = self.onboard_rows(cx);
        if rows.is_empty() {
            return;
        }
        let at = rows.iter().position(|row| row.map(|t| t.id.as_str()) == self.hire.onboard.pick.as_deref()).unwrap_or(0) as isize;
        let next = (at + by).rem_euclid(rows.len() as isize) as usize;
        self.hire.onboard.pick = rows[next].map(|t| t.id.clone());
        cx.notify();
    }

    /// Continue: a template goes on to "Make it yours"; a blank bot to the Hire page.
    pub(in crate::shell) fn onboard_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboard_template().is_none() {
            self.hire_apply_template(None, window, cx);
            self.close_onboard(window, cx);
            return;
        }
        let name = self.new_fox.name.read(cx).text().to_string();
        let ui = &mut self.hire.onboard;
        ui.step = Some(Step::Face);
        if let Choice::Sample(ix) = self.new_fox.portrait.choice {
            ui.fox = ix;
        }
        ui.name.update(cx, |input, cx| input.set_text(name, window, cx));
        let handle = gpui::Focusable::focus_handle(self.hire.onboard.name.read(cx), cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Puts the dialog's picks into the Hire page's form: the template, the name and the face.
    fn onboard_fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.hire.onboard.pick.clone();
        self.hire_apply_template(id.as_deref(), window, cx);
        let name = self.hire.onboard.name.read(cx).text().to_string();
        if !name.trim().is_empty() {
            self.new_fox.name.update(cx, |input, cx| input.set_text(name, window, cx));
        }
        let ui = &self.hire.onboard;
        match ui.tab {
            FaceTab::Foxes if ui.tint == 0 => {
                self.new_fox.portrait.choice = Choice::Sample(ui.fox);
                self.new_fox.portrait.tint = 0;
            },
            FaceTab::Foxes => {
                let (image, bytes) = tinted(ui.fox, ui.tint);
                self.new_fox.portrait.choice =
                    Choice::Upload { portrait: loomfox_core::fox::Portrait { ext: "png".into(), bytes }, image };
            },
            FaceTab::Monogram => {
                let name = self.hire.onboard.name.read(cx).text().to_string();
                self.new_fox.portrait.choice = match monogram(&name, ui.mono, ui.tint) {
                    Some((image, bytes)) => {
                        Choice::Upload { portrait: loomfox_core::fox::Portrait { ext: "png".into(), bytes }, image }
                    },
                    // Not drawn: no portrait, so it shows its initial.
                    None => Choice::Current { name: String::new(), portrait: None },
                };
            },
            // The upload is already the form's choice.
            FaceTab::Upload => {},
        }
    }

    fn onboard_hire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_fox.busy {
            return;
        }
        if self.hire.onboard.tab == FaceTab::Upload && !matches!(self.new_fox.portrait.choice, Choice::Upload { .. }) {
            self.new_fox.portrait.error = Some("Choose a picture first, or pick a face.".into());
            cx.notify();
            return;
        }
        self.onboard_fill(window, cx);
        self.create_new_fox(window, cx);
    }

    /// The next name from the list that no bot here has.
    fn onboard_suggest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let taken: Vec<String> =
            self.current_company().map(|c| c.profiles.iter().map(|fox| fox.name.to_lowercase()).collect()).unwrap_or_default();
        let names = super::hire_page::NAMES;
        for _ in 0..names.len() {
            let name = names[self.hire.next_name % names.len()];
            self.hire.next_name += 1;
            if !taken.contains(&name.to_lowercase()) && *name != *self.hire.onboard.name.read(cx).text() {
                self.hire.onboard.name.update(cx, |input, cx| input.set_text(name, window, cx));
                break;
            }
        }
    }

    /// The dialog, over the whole Hire page, when it is open.
    pub(in crate::shell) fn hire_onboard(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let step = self.hire.onboard.step?;
        let (left, right) = match step {
            Step::Goal => (self.onboard_goal_preview(theme), self.onboard_goal(theme, cx)),
            Step::Face => (self.onboard_face_preview(theme, cx), self.onboard_face(theme, cx)),
        };
        let card = div()
            .id("onboard-card")
            .w(px(1040.0))
            .h(px(660.0))
            .flex()
            .gap_3()
            .p_3()
            .rounded(px(24.0))
            .border_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x121214))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .w(px(440.0))
                    .flex_none()
                    .rounded(px(16.0))
                    .border_1()
                    .border_color(gpui::rgb(0x232326))
                    .bg(gpui::rgb(0x18181a))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(18.0))
                    .px(px(44.0))
                    .py(px(40.0))
                    .children(screws())
                    .child(left),
            )
            .child(div().flex_1().min_w_0().flex().flex_col().gap_4().pt(px(28.0)).pb(px(20.0)).pl(px(20.0)).pr(px(24.0)).child(right));
        Some(
            div()
                .id("onboard")
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x050506b8))
                .flex()
                .items_center()
                .justify_center()
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    let step = this.hire.onboard.step;
                    match (event.keystroke.key.as_str(), step) {
                        ("down", Some(Step::Goal)) => this.onboard_move(1, cx),
                        ("up", Some(Step::Goal)) => this.onboard_move(-1, cx),
                        ("enter", Some(Step::Goal)) => this.onboard_continue(window, cx),
                        ("enter", Some(Step::Face)) => this.onboard_hire(window, cx),
                        ("escape", Some(Step::Goal)) if this.hire.onboard.cancels => {
                            this.hire.onboard.step = None;
                            this.close_settings(cx);
                        },
                        ("escape", Some(Step::Goal)) => this.close_onboard(window, cx),
                        ("escape", Some(Step::Face)) => {
                            this.hire.onboard.step = Some(Step::Goal);
                            cx.notify();
                        },
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(card)
                .into_any_element(),
        )
    }

    fn onboard_goal_preview(&self, theme: &Theme) -> AnyElement {
        let title = |text: String| {
            div().text_size(px(28.0)).font_weight(FontWeight::BOLD).text_color(brand::cream()).text_center().child(text)
        };
        let about = |text: String| div().text_size(px(15.0)).line_height(px(23.0)).text_color(theme.muted_foreground).text_center().child(text);
        let Some(t) = self.onboard_template() else {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(18.0))
                .child(
                    div()
                        .size(px(132.0))
                        .rounded(px(32.0))
                        .border_2()
                        .border_dashed()
                        .border_color(gpui::rgb(0x3a3a3d))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(PLUS).size(px(56.0)).text_color(theme.muted_foreground)),
                )
                .child(title("Start from scratch".into()))
                .child(about("A blank bot. You write what it owns and pick its skills, or describe it and your CEO drafts the rest.".into()))
                .into_any_element();
        };
        let library: Vec<String> = super::hire_page::library().into_iter().map(|skill| skill.name).collect();
        let chips = t.skills.iter().map(|name| chip(name, true)).chain(
            t.library.iter().filter(|name| library.contains(name)).map(|name| chip(name, false)),
        );
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(18.0))
            .child(template_tile(t, 132.0))
            .child(title(t.name.clone()))
            .child(about(t.about.clone()))
            .child(
                div()
                    .w_full()
                    .mt(px(6.0))
                    .pt(px(18.0))
                    .border_t_1()
                    .border_color(gpui::rgb(0x2a2a2d))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child("Comes with"))
                    .child(div().flex().flex_wrap().gap(px(6.0)).children(chips))
                    .child(
                        div()
                            .flex()
                            .gap(px(14.0))
                            .text_xs()
                            .text_color(gpui::rgb(0x8d8c90))
                            .child(div().flex().items_center().gap(px(6.0)).child(div().size(px(6.0)).rounded_full().bg(brand::fox_orange())).child("Loomfox preset"))
                            .when(t.library.iter().any(|name| library.contains(name)), |this| {
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(div().w(px(12.0)).h(px(1.0)).border_t_1().border_dashed().border_color(gpui::rgb(0x8d8c90)))
                                        .child("from your skills library"),
                                )
                            }),
                    )
                    .children(asks_line(&t.ask_before).map(|line| div().text_xs().text_color(theme.muted_foreground).child(line))),
            )
            .into_any_element()
    }

    fn onboard_goal(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.onboard_rows(cx);
        let pick = self.hire.onboard.pick.clone();
        let none = rows.is_empty();
        let list = rows.into_iter().enumerate().map(|(ix, row)| {
            let id = row.map(|t| t.id.clone());
            let on = id == pick;
            let (lead, name, line): (AnyElement, String, String) = match row {
                None => (
                    div().size(px(28.0)).flex().items_center().justify_center().child(icon(PLUS).size(px(18.0)).text_color(theme.muted_foreground)).into_any_element(),
                    "Start from scratch".into(),
                    "A blank bot".into(),
                ),
                Some(t) => (template_tile(t, 28.0).into_any_element(), t.name.clone(), t.tagline.clone()),
            };
            probed(
                format!("onboard-row-{}", id.as_deref().unwrap_or("scratch")),
                div()
                    .id(("onboard-row", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                    .when(on, |this| this.bg(gpui::rgb(0x1d1711)))
                    .when(!on, |this| this.hover(|style| style.bg(gpui::rgb(0x1c1c1f))))
                    .cursor_pointer()
                    .child(lead)
                    .child(div().flex_none().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_sm().text_color(gpui::rgb(0x8d8c90)).child(line))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        this.hire.onboard.pick = id.clone();
                        // A second click on the picked row goes on, like Continue.
                        if event.click_count() > 1 {
                            this.onboard_continue(window, cx);
                        }
                        cx.notify();
                    })),
            )
        });
        let next = if self.onboard_template().is_some() { "Continue" } else { "Start blank" };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child("What’s your goal?"))
                    .child(div().text_size(px(15.0)).line_height(px(22.0)).text_color(theme.muted_foreground).child(
                        "Give a bot an outcome to own. It plans the work, starts sessions with your agents and keeps going until it’s done.",
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(gpui::rgb(0x2a2a2d))
                    .bg(gpui::rgb(0x0f0f11))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(gpui::rgb(0x232326))
                            .child(icon(SEARCH).text_color(gpui::rgb(0x6f6e72)))
                            .child(div().flex_1().child(probed("onboard-search", self.hire.onboard.search.clone()))),
                    )
                    .child(
                        div()
                            .id("onboard-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(list)
                            .when(none, |this| {
                                this.child(div().p_3().text_sm().text_color(gpui::rgb(0x8d8c90)).child(
                                    "No template matches. Start from scratch, or describe who you need and your CEO drafts it.",
                                ))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(steps(1, theme))
                    .child(div().flex_1())
                    .child(probed(
                        "onboard-describe",
                        link("onboard-describe", "Describe who you need instead", theme)
                            .on_click(cx.listener(|this, _, window, cx| this.close_onboard(window, cx))),
                    ))
                    .child(probed(
                        "onboard-continue",
                        pill_button("onboard-continue", next.into(), false, {
                            let this = cx.entity().downgrade();
                            move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.onboard_continue(window, cx));
                            }
                        }),
                    )),
            )
            .into_any_element()
    }

    /// The face as picked, at `size`.
    fn onboard_face_image(&self, size: f32, cx: &Context<Self>) -> AnyElement {
        let ui = &self.hire.onboard;
        let radius = px(size * 0.22);
        match ui.tab {
            FaceTab::Foxes => img(tinted(ui.fox, ui.tint).0).size(px(size)).rounded(radius).object_fit(ObjectFit::Cover).into_any_element(),
            FaceTab::Monogram => match monogram(&ui.name.read(cx).text(), ui.mono, ui.tint) {
                Some((image, _)) => img(image).size(px(size)).rounded(radius).into_any_element(),
                None => crate::shell::molecules::foxes::fox_avatar(&ui.name.read(cx).text(), None, size),
            },
            FaceTab::Upload => match &self.new_fox.portrait.choice {
                Choice::Upload { image, .. } => img(image.clone()).size(px(size)).rounded(radius).object_fit(ObjectFit::Cover).into_any_element(),
                _ => div()
                    .size(px(size))
                    .rounded(radius)
                    .bg(gpui::rgb(TINTS[ui.tint].1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_6()
                    .text_sm()
                    .text_color(gpui::rgb(0x3a2a1a))
                    .child("Your picture goes here")
                    .into_any_element(),
            },
        }
    }

    fn onboard_face_preview(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(t) = self.onboard_template() else { return div().into_any_element() };
        let manager = if self.new_fox.reports_to == loomfox_core::fox::GOD {
            "you".to_string()
        } else {
            self.current_company().and_then(|c| c.profile(&self.new_fox.reports_to)).map(|fox| fox.name.clone()).unwrap_or_else(|| "you".into())
        };
        let agent = self.agent_label(&self.hire_agent_id());
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.0))
            .child(self.onboard_face_image(196.0, cx))
            .child(
                div()
                    .w(px(220.0))
                    .pb(px(2.0))
                    .border_b_1()
                    .border_dashed()
                    .border_color(gpui::rgb(0x3a3a3d))
                    .text_size(px(28.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(brand::cream())
                    .child(probed("onboard-name", self.hire.onboard.name.clone())),
            )
            .child(probed(
                "onboard-suggest",
                div()
                    .id("onboard-suggest")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_sm()
                    .text_color(brand::apricot())
                    .cursor_pointer()
                    .child(icon(ROTATE_CW).size(px(13.0)).text_color(brand::apricot()))
                    .child("Suggest another name")
                    .on_click(cx.listener(|this, _, window, cx| this.onboard_suggest(window, cx))),
            ))
            .child(div().text_size(px(15.0)).text_color(theme.muted_foreground).child(format!("{} · reports to {manager}", t.name)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(6.0))
                    .children(t.skills.iter().map(|name| chip(name, true)))
                    .child(
                        div().px(px(10.0)).py(px(3.0)).rounded_full().border_1().border_color(gpui::rgb(0x3a3a3d)).text_xs().child(agent),
                    ),
            )
            .into_any_element()
    }

    fn onboard_face(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.hire.onboard;
        let tab = |id: &'static str, label: &'static str, which: FaceTab| {
            let on = ui.tab == which;
            probed(
                id,
                div()
                    .id(id)
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                    .when(on, |this| this.bg(gpui::rgb(0x1d1711)).text_color(brand::cream()))
                    .when(!on, |this| this.text_color(theme.muted_foreground))
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hire.onboard.tab = which;
                        this.new_fox.portrait.error = None;
                        cx.notify();
                    })),
            )
        };
        // Six to a row, the last cell for a picture of your own.
        let cell = 74.0;
        let body: AnyElement = match ui.tab {
            FaceTab::Foxes => div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .children((0..SAMPLES.len()).map(|ix| {
                    let on = ui.fox == ix;
                    probed(
                        format!("onboard-fox-{ix}"),
                        div()
                            .id(("onboard-fox", ix))
                            .size(px(cell))
                            .p(px(3.0))
                            .rounded(px(12.0))
                            .border_2()
                            .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                            .bg(if on { gpui::rgb(0x1d1711) } else { gpui::rgb(0x161618) })
                            .cursor_pointer()
                            .child(img(tinted(ix, ui.tint).0).size_full().rounded(px(9.0)).object_fit(ObjectFit::Cover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hire.onboard.fox = ix;
                                cx.notify();
                            })),
                    )
                }))
                .child(probed(
                    "onboard-own",
                    div()
                        .id("onboard-own")
                        .size(px(cell))
                        .rounded(px(12.0))
                        .border_2()
                        .border_dashed()
                        .border_color(gpui::rgb(0x303032))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .child(icon(PLUS).size(px(16.0)).text_color(theme.muted_foreground))
                        .child("Your own")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.hire.onboard.tab = FaceTab::Upload;
                            cx.notify();
                        })),
                ))
                .into_any_element(),
            // Four letterings of its initials, on the color picked below.
            FaceTab::Monogram => {
                let name = ui.name.read(cx).text().to_string();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(div().flex().gap(px(10.0)).children((0..MONO_STYLES.len()).map(|ix| {
                        let on = ui.mono == ix;
                        let face: AnyElement = match monogram(&name, ix, ui.tint) {
                            Some((image, _)) => img(image).size_full().rounded(px(11.0)).into_any_element(),
                            None => div().into_any_element(),
                        };
                        probed(
                            format!("onboard-mono-{ix}"),
                            div()
                                .id(("onboard-mono", ix))
                                .size(px(112.0))
                                .p(px(4.0))
                                .rounded(px(14.0))
                                .border_2()
                                .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                                .bg(if on { gpui::rgb(0x1d1711) } else { gpui::rgb(0x161618) })
                                .cursor_pointer()
                                .child(face)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hire.onboard.mono = ix;
                                    cx.notify();
                                })),
                        )
                    })))
                    .child(
                        div().text_size(px(13.0)).text_color(gpui::rgb(0x8d8c90)).child("Initials from its name, on the color you pick below."),
                    )
                    .into_any_element()
            },
            FaceTab::Upload => div()
                .id("onboard-drop")
                .flex_1()
                .min_h(px(220.0))
                .px_5()
                .rounded(px(14.0))
                .border_2()
                .border_dashed()
                .border_color(gpui::rgb(0x303032))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(icon(ARROW_UP_FROM_LINE).size(px(28.0)).text_color(theme.muted_foreground))
                .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(brand::fox_orange()))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    if let Some(path) = paths.paths().first() {
                        this.portrait_from_file(path.clone(), |this| &mut this.new_fox.portrait, window, cx);
                    }
                }))
                .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Drop a picture, or choose a file"))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_center()
                        .text_color(theme.muted_foreground)
                        .child("PNG, JPEG or WebP up to 5 MB, square works best. Saved as its portrait."),
                )
                .child(probed(
                    "onboard-upload",
                    ghost("onboard-upload", "Choose file…").on_click(cx.listener(|this, _, window, cx| {
                        this.upload_portrait(|this| &mut this.new_fox.portrait, window, cx)
                    })),
                ))
                .when_some(self.new_fox.portrait.error.clone(), |this, error| {
                    this.child(div().text_xs().text_color(theme.destructive).child(error))
                })
                .into_any_element(),
        };
        let swatches = TINTS.iter().enumerate().map(|(ix, (name, hex))| {
            let on = ui.tint == ix;
            probed(
                format!("onboard-tint-{ix}"),
                Tooltip::new(("onboard-tint-tip", ix), *name).trigger(div()
                    .id(("onboard-tint", ix))
                    .size(px(34.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                    .p(px(3.0))
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(gpui::rgb(*hex)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hire.onboard.tint = ix;
                        cx.notify();
                    })),
                ),
            )
        });
        let name = self.hire.onboard.name.read(cx).text().trim().to_string();
        let label = if self.new_fox.busy { "Hiring…".to_string() } else { format!("Hire {}", if name.is_empty() { "bot" } else { &name }) };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child("Make it yours"))
                    .child(div().text_size(px(15.0)).line_height(px(22.0)).text_color(theme.muted_foreground).child(
                        "Pick a face and a name. Skills, agent and budget can change any time in its settings.",
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .p(px(14.0))
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(gpui::rgb(0x2a2a2d))
                    .bg(gpui::rgb(0x0f0f11))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(tab("onboard-tab-foxes", "Foxes", FaceTab::Foxes))
                            .child(tab("onboard-tab-monogram", "Monogram", FaceTab::Monogram))
                            .child(tab("onboard-tab-upload", "Upload", FaceTab::Upload))
                            .child(div().flex_1())
                            .child(probed(
                                "onboard-shuffle",
                                Tooltip::new("onboard-shuffle-tip", "Surprise me").trigger(div()
                                    .id("onboard-shuffle")
                                    .size(px(36.0))
                                    .rounded(px(10.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(icon(SHUFFLE).text_color(theme.muted_foreground))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let ui = &mut this.hire.onboard;
                                        ui.tab = FaceTab::Foxes;
                                        ui.fox = (ui.fox + 4) % SAMPLES.len();
                                        ui.tint = (ui.tint + 4) % TINTS.len();
                                        cx.notify();
                                    })),
                                ),
                            )),
                    )
                    .child(body),
            )
            .when(ui.tab != FaceTab::Upload, |this| this.child(div().flex().justify_between().px_1().children(swatches)))
            // Your OK for its agent's folder trust, given once here (see `trust_toggle`).
            .when_some(
                self.agents.spec(&self.hire_agent_id()).filter(|spec| spec.caps.folder_trust != loomfox_core::agents::FolderTrust::None),
                |this, spec| {
                    let name = ui.name.read(cx).text().trim().to_string();
                    this.child(div().px_1().child(super::hire_page::trust_toggle(
                        "onboard-trust-folders",
                        self.hire.trust_folders,
                        &name,
                        &spec.name,
                        theme,
                        cx.listener(|this, on: &bool, _, cx| {
                            this.hire.trust_folders = *on;
                            cx.notify();
                        }),
                    )))
                },
            )
            .when_some(self.new_fox.error.clone(), |this, error| {
                this.child(probed("onboard-error", div().text_xs().text_color(theme.destructive).child(error)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(steps(2, theme))
                    .child(div().flex_1())
                    .child(probed(
                        "onboard-customize",
                        link("onboard-customize", "Customize everything", theme).on_click(cx.listener(|this, _, window, cx| {
                            this.onboard_fill(window, cx);
                            this.close_onboard(window, cx);
                        })),
                    ))
                    .child(probed(
                        "onboard-back",
                        ghost("onboard-back", "Back").on_click(cx.listener(|this, _, window, cx| {
                            this.hire.onboard.step = Some(Step::Goal);
                            let handle = gpui::Focusable::focus_handle(this.hire.onboard.search.read(cx), cx);
                            window.focus(&handle, cx);
                            cx.notify();
                        })),
                    ))
                    .child(probed(
                        "onboard-hire",
                        pill_button("onboard-hire", label, false, {
                            let this = cx.entity().downgrade();
                            move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.onboard_hire(window, cx));
                            }
                        }),
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tint_turns_the_paper_into_it_and_keeps_the_ink() {
        let bytes = tint_png(SAMPLES[0], TINTS[0].1, TINTS[5].1).unwrap();
        let image = image::load_from_memory(&bytes).unwrap().into_rgba8();
        let corner = image.get_pixel(2, 2).0;
        let sky = TINTS[5].1;
        let want = [(sky >> 16) & 0xff, (sky >> 8) & 0xff, sky & 0xff];
        for ix in 0..3 {
            assert!((i32::from(corner[ix]) - want[ix] as i32).abs() <= 12, "{corner:?} vs {want:?}");
        }
    }

    #[test]
    fn initials_take_a_letter_from_each_of_two_words() {
        assert_eq!(initials("juniper"), "J");
        assert_eq!(initials("  ada   lovelace byron "), "AL");
        assert_eq!(initials("élodie ñu"), "ÉÑ");
        assert_eq!(initials("狐 bot"), "狐B");
        assert_eq!(initials(""), "?");
        assert_eq!(initials("   "), "?");
    }

    #[test]
    fn a_name_cannot_break_the_monogram_svg() {
        assert_eq!(escape_xml(r#"<a&"b'>"#), "&lt;a&amp;&quot;b&apos;&gt;");
    }

    #[test]
    fn a_monogram_is_its_tint_with_dark_initials() {
        for (style, lettering) in MONO_STYLES.iter().enumerate() {
            let bytes = monogram_png(&initials("Ada Lovelace"), style, TINTS[5].1).unwrap();
            let image = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert_eq!(image.dimensions(), (MONO_SIDE, MONO_SIDE));
            let sky = TINTS[5].1;
            let rgb = |hex: u32| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255];
            let (ground, ink) = if lettering.4 { (MONO_INK, sky) } else { (sky, MONO_INK) };
            assert_eq!(image.get_pixel(4, 4).0, rgb(ground), "style {style}");
            // The letters are drawn: the middle band holds pixels in the ink.
            let mid = MONO_SIDE / 2;
            let inked = (MONO_SIDE / 4..MONO_SIDE * 3 / 4)
                .flat_map(|x| (mid - 20..mid + 20).map(move |y| (x, y)))
                .filter(|&(x, y)| image.get_pixel(x, y).0 == rgb(ink))
                .count();
            assert!(inked > 100, "style {style}: {inked} inked pixels");
        }
    }

    #[test]
    fn every_template_icon_is_drawn() {
        for t in bots::templates() {
            assert!(!std::ptr::eq(template_icon(&t.icon), icons::BOT), "{} has icon {}", t.id, t.icon);
        }
    }

    #[test]
    fn the_template_card_lists_what_it_asks_before() {
        let keys = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        assert_eq!(super::asks_line(&keys(&["merge", "spend"])).as_deref(), Some("Asks you before merging into its base branch and spending past a limit."));
        assert_eq!(
            super::asks_line(&keys(&["merge", "publish", "spend"])).as_deref(),
            Some("Asks you before merging into its base branch, publishing and spending past a limit.")
        );
        assert_eq!(super::asks_line(&keys(&["nonsense"])), None);
    }
}
