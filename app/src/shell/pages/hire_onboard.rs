//! Hire a bot, in two steps: "What's your goal?" (a template from the loomfoxAI/bots list, a
//! blank bot, or "Describe who you need instead": a draft from the CEO), then "Make it yours" (a
//! face, a name, its role and manager; "Customize everything" shows the rest of the form in the
//! same card). Every way to hire a bot opens it, and both steps fit the default window. Hire
//! writes the bot through the form's own path ([`super::hire_page`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    AnimationExt, AnyElement, Context, Entity, ExternalPaths, FocusHandle, FontWeight, Hsla, Image, ImageFormat, ObjectFit, Subscription,
    Window, div, img, prelude::*, px, rgb,
};
use loomfox_core::fox::GOD;
use loomfox_core::bots::{self, Template};

use crate::shell::Shell;
use crate::shell::molecules::portraits::{Choice, SAMPLES, sample_image};
use crate::shell::organisms::worker_settings::{field, field_row, pill_chip, select_trigger};
use crate::shell::pages::onboarding::{pill_button, probed, probed_shrink};
use crate::tokens::brand;
use crate::tokens::fonts;
use crate::tokens::icons::{self, ARROW_UP_FROM_LINE, PLUS, ROTATE_CW, SEARCH, SHUFFLE, SPARKLES, icon};
use crate::tokens::theme::Theme;
use crate::ui::dropdown_menu::{DropdownMenu, MenuItem};
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::motion;
use crate::ui::popover::Side;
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
    /// What's your goal? shows the brief to draft from instead of the templates.
    pub describe: bool,
    /// Make it yours shows the rest of the form ("Customize everything") instead of the faces.
    pub more: bool,
    /// You have touched the dialog (a key or a click) since it opened. A plain Return hires
    /// only then: a dialog a chat opened under your typing must not take the Return you meant
    /// for the chat.
    pub armed: bool,
    /// The dialog's own focus, not a field's: a dialog that came up by itself holds the keys
    /// here, so Escape reaches it and typing goes nowhere.
    focus: FocusHandle,
    /// Where focus was when a chat opened Hire (the chat's composer); Escape closes back there.
    return_focus: Option<FocusHandle>,
    /// Counts the dialog's closings: each opening animates in under a fresh key.
    opened: usize,
    /// The step that is fading out after a close, drawn until [`motion::EXIT`] has passed.
    leaving: Option<Step>,
    /// Counts step changes (Continue, Back, the brief, Customize everything): each one fades
    /// the new step in, sliding from the side the user went (`direction`: 1 forward, -1 back,
    /// 0 in place).
    step_gen: usize,
    direction: f32,
    _subscriptions: Vec<Subscription>,
}

impl OnboardUi {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx).bare().font_size(px(15.0)).placeholder("Search templates"));
        let name = cx.new(|cx| TextInput::new(cx).bare().centered().font_size(px(24.0)).placeholder("Name"));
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
            describe: false,
            more: false,
            armed: false,
            focus: cx.focus_handle(),
            return_focus: None,
            opened: 0,
            leaving: None,
            step_gen: 0,
            direction: 0.0,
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
    // Spaced capitals in place of the board's typewriter face: no monospace anywhere.
    ("Inter", 500, 0.3, 0.16, false),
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

/// "Asks you before merging into its base branch and spending past a limit.": the template's asks, in the
/// labels Bot settings shows. None when it asks nothing.
fn asks_line(keys: &[String]) -> Option<String> {
    let labels: Vec<String> = keys
        .iter()
        .filter_map(|key| loomfox_core::worker::ASK_BEFORE.iter().find(|(id, _)| id == key).map(|(_, label)| label.to_lowercase()))
        .collect();
    (!labels.is_empty()).then(|| t!("hire.asks_before", what = crate::shell::templates::companies::and_list(&labels)).into_owned())
}

/// The four corner screws on the preview panel, as in the design.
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
        .child(div().ml(px(6.0)).text_xs().text_color(theme.muted_foreground).child(t!("hire.step", n = n)))
        .into_any_element()
}

/// A text button: muted, underlined on hover.
fn link(id: &'static str, label: impl Into<gpui::SharedString>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .text_sm()
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(|style| style.text_color(gpui::rgb(0xF6F5F4)))
        .active(|style| style.opacity(0.7))
        .child(label.into())
}

/// A ghost pill, beside the chalk one.
fn ghost(id: &'static str, label: impl Into<gpui::SharedString>) -> gpui::Stateful<gpui::Div> {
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
        .hover(|style| style.border_color(gpui::rgb(0x6f6e72)).bg(gpui::rgb(0x1c1c1f)))
        .active(|style| style.opacity(0.85))
        .child(label.into())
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

impl OnboardUi {
    /// A new step is shown: it comes in from `direction` (1 forward, -1 back, 0 in place).
    fn stepped(&mut self, direction: f32) {
        self.step_gen += 1;
        self.direction = direction;
    }
}

impl Shell {
    /// Opens the dialog on its first step, the templates showing.
    pub(in crate::shell) fn open_onboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ui = &mut self.hire.onboard;
        ui.step = Some(Step::Goal);
        ui.describe = false;
        ui.more = false;
        ui.armed = true;
        ui.return_focus = None;
        ui.search.update(cx, |input, cx| input.set_text("", window, cx));
        if ui.pick.as_deref().and_then(bots::template).is_none() {
            ui.pick = bots::templates().first().map(|t| t.id.clone());
        }
        self.focus_onboard(window, cx);
        cx.notify();
    }

    /// Focus where the step shown starts: the search, the brief, or the name.
    fn focus_onboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let ui = &self.hire.onboard;
        let input = match (ui.step, ui.describe) {
            (Some(Step::Face), _) => &ui.name,
            (_, true) => &self.hire.brief,
            _ => &ui.search,
        };
        let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&handle, cx);
    }

    /// Closes Hire, back where it was opened from: a chat gets its composer back, with what you
    /// were typing.
    pub(in crate::shell) fn close_hire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It fades out from the step it was on, then is gone; the next opening animates anew.
        if let Some(step) = self.hire.onboard.step.take() {
            let ui = &mut self.hire.onboard;
            ui.leaving = Some(step);
            ui.opened += 1;
            let opened = ui.opened;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::EXIT).await;
                let _ = this.update(cx, |this, cx| {
                    if this.hire.onboard.opened == opened {
                        this.hire.onboard.leaving = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let back = self.hire.onboard.return_focus.take();
        self.new_fox.open = false;
        // A draft still being written is dropped.
        self.hire.run += 1;
        self.hire.busy = None;
        self.refocus = true;
        cx.notify();
        if let Some(back) = back {
            self.refocus = false;
            window.focus(&back, cx);
        }
    }

    /// Make it yours came up by itself (a chat answer, a finished draft), maybe while you were
    /// typing: it takes no Return and no typing until you click it. Escape still reaches it.
    fn onboard_hold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hire.onboard.armed = false;
        window.focus(&self.hire.onboard.focus, cx);
    }

    /// "Describe who you need instead" and back: the brief, or the templates. Leaving the brief
    /// drops a draft still being written.
    pub(in crate::shell) fn onboard_describe(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !on && self.hire.busy.is_some() {
            self.hire.run += 1;
            self.hire.busy = None;
        }
        self.hire.error = None;
        if self.hire.onboard.describe != on {
            self.hire.onboard.stepped(if on { 1.0 } else { -1.0 });
        }
        self.hire.onboard.describe = on;
        self.focus_onboard(window, cx);
        cx.notify();
    }

    /// The rows the search leaves: None is Start from scratch, first when it matches.
    fn onboard_rows(&self, cx: &gpui::App) -> Vec<Option<&'static Template>> {
        let query = self.hire.onboard.search.read(cx).text().trim().to_lowercase();
        let mut rows: Vec<Option<&'static Template>> = Vec::new();
        if query.is_empty() || "start from scratch blank".contains(&query) || t!("hire.scratch").to_lowercase().contains(&query) {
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

    /// The template the form was filled from: what Make it yours describes.
    fn hire_template(&self) -> Option<&'static Template> {
        self.hire.template.as_deref().and_then(bots::template)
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

    /// Continue: the pick fills the form (a template, or a blank bot) and goes on to Make it
    /// yours; with the brief showing, it asks for a draft instead. A pick already applied keeps
    /// what was typed since, so Back and Continue lose nothing.
    pub(in crate::shell) fn onboard_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hire.onboard.describe {
            if self.hire.busy.is_none() {
                self.hire_generate(window, cx);
            }
            return;
        }
        let pick = self.hire.onboard.pick.clone();
        let changed = pick != self.hire.template;
        if changed {
            self.hire_apply_template(pick.as_deref(), window, cx);
        }
        self.onboard_to_face(window, cx);
        // A blank bot: you write what it owns and pick its skills, so the rest of the form shows.
        if pick.is_none() && changed {
            self.hire.onboard.more = true;
        }
        cx.notify();
    }

    /// Make it yours, from the form as it is: its name, and its face when that is a sample.
    pub(in crate::shell) fn onboard_to_face(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_fox.name.read(cx).text().to_string();
        let ui = &mut self.hire.onboard;
        if ui.step != Some(Step::Face) || ui.more {
            ui.stepped(1.0);
        }
        ui.step = Some(Step::Face);
        ui.describe = false;
        ui.more = false;
        if let Choice::Sample(ix) = self.new_fox.portrait.choice {
            ui.fox = ix;
            if ui.tab != FaceTab::Foxes && ui.tab != FaceTab::Monogram {
                ui.tab = FaceTab::Foxes;
            }
        }
        ui.name.update(cx, |input, cx| input.set_text(name, window, cx));
        self.focus_onboard(window, cx);
        cx.notify();
    }

    /// A draft landed: it is the whole form, so it opens on Make it yours, its face picked.
    pub(in crate::shell) fn onboard_drafted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hire = &mut self.hire;
        hire.onboard.pick = None;
        hire.template = None;
        hire.presets.clear();
        hire.onboard.tab = FaceTab::Foxes;
        hire.onboard.tint = 0;
        self.onboard_to_face(window, cx);
        // The agent picked its connectors and the rest: the whole form shows, so you see what
        // it chose before Hire.
        self.hire.onboard.more = true;
        self.onboard_hold(window, cx);
    }

    /// Opens Hire on Make it yours, filled in as a chat asked ("hire a designer who reports to
    /// Mira"): its name and role when given, its manager, and the brief for a draft later.
    pub(in crate::shell) fn open_hire_filled(
        &mut self,
        name: String,
        role: String,
        reports_to: Option<String>,
        brief: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let back = window.focused(cx).unwrap_or_else(|| self.root_focus.clone());
        self.open_hire(reports_to, window, cx);
        self.hire.onboard.return_focus = Some(back);
        for (input, value) in [(&self.new_fox.name, name), (&self.new_fox.role, role), (&self.hire.brief, brief)] {
            if !value.trim().is_empty() {
                input.update(cx, |input, cx| input.set_text(value, window, cx));
            }
        }
        // No template: what the chat asked for is the bot.
        self.hire.onboard.pick = None;
        self.onboard_to_face(window, cx);
        self.onboard_hold(window, cx);
    }

    /// Back to What's your goal?, keeping the face and name picked.
    fn onboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.onboard_keep(window, cx);
        self.hire.onboard.step = Some(Step::Goal);
        self.hire.onboard.more = false;
        self.hire.onboard.stepped(-1.0);
        self.focus_onboard(window, cx);
        cx.notify();
    }

    /// Puts Make it yours' name and face into the form.
    fn onboard_keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Hire {name}: the face and name go into the form, and the form is written.
    pub(in crate::shell) fn onboard_hire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_fox.busy {
            return;
        }
        if self.hire.onboard.tab == FaceTab::Upload && !matches!(self.new_fox.portrait.choice, Choice::Upload { .. }) {
            self.hire.onboard.more = false;
            self.new_fox.portrait.error = Some(t!("hire.choose_picture").into_owned());
            cx.notify();
            return;
        }
        self.onboard_keep(window, cx);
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

    /// Every input in the dialog, and whether it takes Return as a new line.
    fn onboard_inputs(&self) -> [(&Entity<TextInput>, bool); 11] {
        let (hire, form) = (&self.hire, &self.new_fox);
        [
            (&hire.onboard.search, false),
            (&hire.onboard.name, false),
            (&form.role, false),
            (&hire.monthly, false),
            (&hire.per_task, false),
            (&hire.model_text, false),
            (&hire.brief, true),
            (&hire.instructions, true),
            (&hire.soul, true),
            (&form.memory, true),
            (&form.name, false),
        ]
    }

    /// The dialog's keys, before its inputs see them: ↑↓ move the pick, Return goes on (or
    /// hires), Escape goes back. Never while an IME composes (Return then commits the syllable),
    /// a plain Return in a box that breaks lines stays a new line, and an open menu takes Escape.
    fn onboard_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.hire.onboard.step else { return };
        if self.onboard_inputs().iter().any(|(input, _)| input.read(cx).is_composing()) {
            return;
        }
        let keys = &event.keystroke.modifiers;
        let armed = self.hire.onboard.armed;
        if key_arms(&event.keystroke.key, self.hire.onboard.focus.is_focused(window)) {
            self.hire.onboard.armed = true;
        }
        let in_lines = self.onboard_inputs().iter().any(|(input, lines)| *lines && input.read(cx).is_focused(window));
        let menu = self.new_fox.reports_open || self.hire.model_open;
        let describe = self.hire.onboard.describe;
        match (event.keystroke.key.as_str(), step) {
            ("down" | "up", Step::Goal) if !describe && !keys.modified() => {
                self.onboard_move(if event.keystroke.key == "down" { 1 } else { -1 }, cx)
            },
            ("enter", _) if keys.shift || keys.alt || keys.control => return,
            ("enter", _) if menu => return,
            ("enter", _) if in_lines && !keys.platform => return,
            ("enter", Step::Goal) => self.onboard_continue(window, cx),
            // Swallowed, so Settings' ⌘↵ doesn't hire either.
            ("enter", Step::Face) if !face_enter_hires(armed) => {},
            ("enter", Step::Face) => self.onboard_hire(window, cx),
            ("escape", _) if menu => {
                self.new_fox.reports_open = false;
                self.hire.model_open = false;
                cx.notify();
            },
            // A chat opened it on Make it yours: there is no first step to go back to.
            ("escape", Step::Face) if self.hire.onboard.return_focus.is_some() => self.close_hire(window, cx),
            ("escape", Step::Face) => self.onboard_back(window, cx),
            ("escape", Step::Goal) if describe => self.onboard_describe(false, window, cx),
            ("escape", Step::Goal) => self.close_hire(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The dialog: What's your goal? or Make it yours, over the page you're on while Hire is open.
    pub(in crate::shell) fn hire_onboard(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = &self.hire.onboard;
        // Closed: drawn a moment longer while it fades out, from the step it was on.
        let (step, leaving) = match (ui.step, ui.leaving) {
            (Some(step), _) => (step, false),
            (None, Some(step)) => (step, true),
            (None, None) => return None,
        };
        let (left, right) = match (step, ui.describe) {
            (Step::Goal, true) => (self.onboard_describe_preview(theme), self.onboard_brief(theme, cx)),
            (Step::Goal, false) => (self.onboard_goal_preview(theme), self.onboard_goal(theme, cx)),
            (Step::Face, _) => (self.onboard_face_preview(theme, cx), self.onboard_face(theme, cx)),
        };
        let reduced = motion::reduced(cx);
        // Each step comes in from the side the user went (Continue: from the right; Back: from
        // the left; Customize everything: a fade in place).
        let (step_gen, direction) = (ui.step_gen, ui.direction);
        let step_in = move |id: &'static str, element: gpui::Div, cx: &mut Context<Self>| {
            element.with_animation((id, step_gen), motion::enter(cx), move |this, t| {
                this.opacity(t).left(px(motion::slide(motion::STEP_SLIDE * direction, t, reduced)))
            })
        };
        // The preview panel: a fixed share of the card. Its content centres while there is room
        // and scrolls once there isn't (a short window).
        let preview = div()
            .relative()
            .w(gpui::relative(0.42))
            .max_w(px(440.0))
            .flex_none()
            .overflow_hidden()
            .rounded(px(16.0))
            .border_1()
            .border_color(gpui::rgb(0x232326))
            .bg(gpui::rgb(0x18181a))
            .children(screws())
            .child(
                div().id("onboard-preview").size_full().overflow_y_scroll().flex().flex_col().px(px(40.0)).py(px(40.0)).child(step_in(
                    "onboard-preview-step",
                    div().relative().my_auto().w_full().flex().flex_col().items_center().child(left),
                    cx,
                )),
            );
        let column = step_in(
            "onboard-step",
            div().relative().flex_1().min_w_0().min_h_0().flex().flex_col().pt(px(28.0)).pb(px(20.0)).pl(px(20.0)).pr(px(24.0)).child(right),
            cx,
        );
        // At most 1040 × 760, and never past the window: the overlay's padding keeps it off the
        // edges, and the steps wrap and scroll inside whatever size is left.
        let card = div()
            .id("onboard-card")
            .debug_selector(|| "onboard-card".into())
            .relative()
            .w_full()
            .max_w(px(1040.0))
            .h_full()
            .max_h(px(760.0))
            .flex()
            .gap_3()
            .p_3()
            .rounded(px(24.0))
            .border_1()
            .border_color(theme.border)
            .bg(gpui::rgb(0x121214))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.hire.onboard.armed = true))
            .child(preview)
            .child(column)
            // Fading out: nothing in it takes a click any more.
            .when(leaving, |this| this.child(div().absolute().inset_0().occlude()));
        // Opening: the scrim fades in and the card rises 8px into place; closing: both fade out.
        let scrim = gpui::rgba(0x050506b8);
        let rise = 8.0;
        let (key, animation) = if leaving {
            (("onboard-leave", ui.opened), gpui::Animation::new(if reduced { motion::REDUCED } else { motion::EXIT }).with_easing(motion::ease_out))
        } else {
            (("onboard-open", ui.opened), motion::enter(cx))
        };
        let card = card.with_animation(key, animation.clone(), move |this, t| {
            let shown = if leaving { 1.0 - t } else { t };
            let lift = if leaving { motion::slide(rise / 2.0, 1.0 - t, reduced) } else { motion::slide(rise, t, reduced) };
            this.opacity(shown).top(px(lift))
        });
        // It covers the top bar: the card starts under it, clear of the window's buttons.
        let overlay = div()
            .id("onboard")
            .absolute()
            .inset_0()
            .occlude()
            .px_6()
            .py(px(crate::shell::templates::code_mode::CODE_TOP_BAR))
            .flex()
            .items_center()
            .justify_center()
            .when(!leaving, |this| {
                this.capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.onboard_key(event, window, cx)))
                    // A click beside the card on the first step closes Hire; on Make it yours it
                    // would drop what was picked, so it does nothing there.
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.hire.onboard.step == Some(Step::Goal) {
                            this.close_hire(window, cx);
                        }
                    }))
                    // The dialog's own focus, on an element no click lands on: a click focuses
                    // what tracks focus under it, and this must never take focus from a field.
                    .child(div().absolute().size_0().track_focus(&self.hire.onboard.focus))
            })
            .child(card)
            .with_animation((if leaving { "onboard-scrim-leave" } else { "onboard-scrim" }, ui.opened), animation, move |this, t| {
                let shown = if leaving { 1.0 - t } else { t };
                this.bg(gpui::Rgba { a: scrim.a * shown, ..scrim })
            });
        Some(overlay.into_any_element())
    }

    fn onboard_goal_preview(&self, theme: &Theme) -> AnyElement {
        let Some(t) = self.onboard_template() else {
            return blank_preview(PLUS, t!("hire.scratch").into_owned(), t!("hire.scratch_about").into_owned(), theme);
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
            .child(preview_title(t.name.clone()))
            .child(preview_about(t.about.clone(), theme))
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
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(t!("hire.comes_with")))
                    .child(div().flex().flex_wrap().gap(px(6.0)).children(chips))
                    .child(
                        div()
                            .flex()
                            .gap(px(14.0))
                            .text_xs()
                            .text_color(gpui::rgb(0x8d8c90))
                            .child(div().flex().items_center().gap(px(6.0)).child(div().size(px(6.0)).rounded_full().bg(brand::fox_orange())).child(t!("hire.loomfox_preset")))
                            .when(t.library.iter().any(|name| library.contains(name)), |this| {
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(div().w(px(12.0)).h(px(1.0)).border_t_1().border_dashed().border_color(gpui::rgb(0x8d8c90)))
                                        .child(t!("hire.from_library")),
                                )
                            }),
                    )
                    .children(asks_line(&t.ask_before).map(|line| div().text_xs().text_color(theme.muted_foreground).child(line))),
            )
            .into_any_element()
    }

    /// What's your goal? with the brief showing: who drafts, and what.
    fn onboard_describe_preview(&self, theme: &Theme) -> AnyElement {
        let who = self.hire_writer().map(|writer| writer.who).unwrap_or_else(|_| t!("hire.your_ceo").into_owned());
        blank_preview(SPARKLES, t!("hire.describe").into_owned(), t!("hire.describe_about", who = who).into_owned(), theme)
    }

    /// The first step's footer: the step dots, a link, and the button that goes on.
    fn onboard_goal_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let describe = self.hire.onboard.describe;
        let busy = self.hire.busy.is_some();
        let next = if describe && busy { t!("hire.drafting_short") } else if describe { t!("hire.draft_it") } else { t!("hire.continue") };
        // The dots at the left, the actions at the right; a narrow card moves the actions to a
        // line of their own.
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_3()
            .child(div().mr_auto().child(steps(1, theme)))
            .child(div().flex().flex_none().items_center().gap_3().child(probed(
                "onboard-describe",
                link("onboard-describe", if describe { t!("hire.pick_template") } else { t!("hire.describe_instead") }, theme)
                    .on_click(cx.listener(move |this, _, window, cx| this.onboard_describe(!describe, window, cx))),
            ))
            .child(probed(
                "onboard-continue",
                pill_button("onboard-continue", next.into_owned(), false, {
                    let this = cx.entity().downgrade();
                    move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.onboard_continue(window, cx));
                    }
                })
                .when(describe && busy, |this| this.opacity(0.6).cursor_default()),
            )))
            .into_any_element()
    }

    /// The step's heading and its line.
    fn onboard_heading(title: String, line: String, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_size(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(brand::cream()).child(title))
            .child(div().text_size(px(15.0)).line_height(px(22.0)).text_color(theme.muted_foreground).child(line))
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
                    t!("hire.scratch").into_owned(),
                    t!("hire.scratch_line").into_owned(),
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
                    .active(|style| style.bg(gpui::rgb(0x222225)))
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
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(Self::onboard_heading(t!("hire.goal_title").into_owned(), t!("hire.goal_line").into_owned(), theme))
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
                                this.child(probed("onboard-none", div().p_3().text_sm().text_color(gpui::rgb(0x8d8c90)).child(t!("hire.no_match"))))
                            }),
                    ),
            )
            .child(self.onboard_goal_footer(theme, cx))
            .into_any_element()
    }

    /// "Describe who you need instead": the brief, examples to start from, and what the draft
    /// is doing.
    fn onboard_brief(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tries = super::hire_page::TRIES.iter().enumerate().map(|(ix, key)| {
            let text = t!(*key).into_owned();
            probed(
                format!("hire-try-{ix}"),
                pill_chip(("hire-try", ix), text.clone(), false, theme).on_click(cx.listener(move |this, _, window, cx| {
                    let text = text.clone();
                    this.hire.brief.update(cx, |input, cx| input.set_text(text, window, cx));
                })),
            )
        });
        let status = match (&self.hire.busy, &self.hire.error) {
            (Some(busy), _) => probed("hire-busy", div().text_xs().text_color(theme.muted_foreground).child(busy.clone())),
            (None, Some(error)) => probed("hire-error", div().text_xs().text_color(theme.destructive).child(error.clone())),
            (None, None) => div().text_xs().text_color(theme.muted_foreground).child(t!("hire.draft_line")).into_any_element(),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(Self::onboard_heading(t!("hire.goal_title").into_owned(), t!("hire.describe_line").into_owned(), theme))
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
                    .child(div().h(px(168.0)).child(probed("hire-brief", self.hire.brief.clone())))
                    .child(field(t!("hire.try"), None, div().flex().flex_wrap().gap_2().children(tries), theme))
                    .child(status),
            )
            .child(self.onboard_goal_footer(theme, cx))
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
                    .child(t!("hire.picture_here"))
                    .into_any_element(),
            },
        }
    }

    /// Make it yours' preview: the face, its name, what it is and who it reports to (both
    /// editable here), then its skills and agent.
    fn onboard_face_preview(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let template = self.hire_template();
        let company = self.current_company();
        let manager = if self.new_fox.reports_to == GOD {
            t!("hire.you").into_owned()
        } else {
            company.and_then(|c| c.profile(&self.new_fox.reports_to)).map(|fox| fox.name.clone()).unwrap_or_else(|| t!("hire.you").into_owned())
        };
        let role = self.new_fox.role.read(cx).text().trim().to_string();
        let what = template.map(|t| t.name.clone()).unwrap_or_else(|| if role.is_empty() { t!("hire.new_bot").into_owned() } else { role.clone() });
        // "reports to you", lowercase in the line; the menu says "You".
        let to = if self.new_fox.reports_to == GOD { t!("hire.you_lower").into_owned() } else { manager.clone() };
        let summary = t!("hire.summary", what = what, manager = to).into_owned();
        let mut reports = DropdownMenu::new("hire-reports-menu", self.new_fox.reports_open)
            .full_width(true)
            .side(Side::Bottom)
            .width(px(200.0))
            .trigger(probed("hire-reports", select_trigger("hire-reports", manager, theme)))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.new_fox.reports_open = *open;
                cx.notify();
            }));
        let choices = std::iter::once((GOD.to_string(), t!("hire.you").into_owned()))
            .chain(company.into_iter().flat_map(|c| c.profiles.iter()).filter(|fox| !fox.pending).map(|fox| (fox.id.clone(), fox.name.clone())));
        for (id, name) in choices {
            let on = self.new_fox.reports_to == id;
            reports = reports.item(MenuItem::new(name).checked(on).on_select(cx.listener(move |this, _, _, cx| {
                this.new_fox.reports_open = false;
                this.new_fox.reports_to = id.clone();
                cx.notify();
            })));
        }
        // Its skills as they will be linked: the template's presets left on, then the library's.
        let presets: Vec<String> = template.map(|t| t.skills.iter().filter(|name| self.hire.presets.contains(*name)).cloned().collect()).unwrap_or_default();
        let agent = Some(self.agent_label(&self.hire_agent_id())).filter(|label| !label.trim().is_empty()).unwrap_or_else(|| t!("hire.pick_agent").into_owned());
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.0))
            .child({
                // A new face fades in where the old one was.
                let ui = &self.hire.onboard;
                let tab = match ui.tab {
                    FaceTab::Foxes => 0,
                    FaceTab::Monogram => 1,
                    FaceTab::Upload => 2,
                };
                let key = ((tab * 64 + ui.fox) * 64 + ui.tint) * 8 + ui.mono;
                let from = if motion::reduced(cx) { 0.0 } else { 0.35 };
                div()
                    .flex_none()
                    .child(self.onboard_face_image(176.0, cx))
                    .with_animation(("onboard-face-shown", key), motion::enter(cx), move |this, t| this.opacity(from + (1.0 - from) * t))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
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
                            .child(t!("hire.suggest_name"))
                            .on_click(cx.listener(|this, _, window, cx| this.onboard_suggest(window, cx))),
                    )),
            )
            // Full width, so long text wraps inside the panel (the probe's wrapper would size to it).
            .child(div().w_full().child(probed_shrink("onboard-summary", div().w_full().text_size(px(15.0)).text_color(theme.muted_foreground).text_center().child(summary))))
            .child(
                div()
                    .w_full()
                    .text_left()
                    .child(
                        field_row(2)
                            .child(field(t!("hire.role"), None, probed("hire-role", self.new_fox.role.clone()), theme))
                            .child(field(t!("hire.reports_to"), None, reports, theme)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(6.0))
                    .children(presets.iter().map(|name| chip(name, true)))
                    .children(self.hire.library.iter().map(|name| chip(name, false)))
                    .child(probed(
                        "onboard-agent",
                        div()
                            .id("onboard-agent")
                            .px(px(10.0))
                            .py(px(3.0))
                            .rounded_full()
                            .border_1()
                            .border_color(gpui::rgb(0x3a3a3d))
                            .text_xs()
                            .cursor_pointer()
                            .hover(|style| style.border_color(gpui::rgb(0x6f6e72)))
                            .child(agent)
                            // Its agent and model are with the rest of the form.
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hire.onboard.more = true;
                                this.hire.onboard.stepped(0.0);
                                cx.notify();
                            })),
                    )),
            )
            // What it may reach, always shown: a draft picks these, and you see them before Hire.
            .children(self.hire_connector_line().map(|line| {
                div().w_full().child(probed_shrink(
                    "onboard-connectors",
                    div().w_full().text_xs().text_color(theme.muted_foreground).text_center().child(line),
                ))
            }))
            .into_any_element()
    }

    fn onboard_faces(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.hire.onboard;
        let tab = |id: &'static str, label: String, which: FaceTab| {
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
                    .when(!on, |this| this.text_color(theme.muted_foreground).hover(|style| style.text_color(brand::cream()).bg(gpui::rgb(0x1c1c1f))))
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
                    let tile = div()
                        .id(("onboard-fox", ix))
                        .size(px(cell))
                        .p(px(3.0))
                        .rounded(px(12.0))
                        .border_2()
                        .bg(if on { gpui::rgb(0x1d1711) } else { gpui::rgb(0x161618) })
                        .cursor_pointer()
                        .when(!on, |this| this.border_color(gpui::transparent_black()).hover(|style| style.border_color(gpui::rgb(0x3a3a3d))))
                        .active(|style| style.opacity(0.85))
                        .child(img(tinted(ix, ui.tint).0).size_full().rounded(px(9.0)).object_fit(ObjectFit::Cover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hire.onboard.fox = ix;
                            cx.notify();
                        }));
                    let tile: AnyElement = if on { selected(tile, ("onboard-fox-on", ix), cx) } else { tile.into_any_element() };
                    probed(format!("onboard-fox-{ix}"), tile)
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
                        .hover(|style| style.border_color(gpui::rgb(0x5a5a5e)).text_color(brand::cream()))
                        .active(|style| style.opacity(0.85))
                        .child(icon(PLUS).size(px(16.0)).text_color(theme.muted_foreground))
                        .child(t!("hire.your_own"))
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
                    .child(div().flex().flex_wrap().gap(px(10.0)).children((0..MONO_STYLES.len()).map(|ix| {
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
                                .when(!on, |this| this.hover(|style| style.border_color(gpui::rgb(0x3a3a3d))))
                                .active(|style| style.opacity(0.85))
                                .child(face)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hire.onboard.mono = ix;
                                    cx.notify();
                                })),
                        )
                    })))
                    .child(div().text_size(px(13.0)).text_color(gpui::rgb(0x8d8c90)).child(t!("hire.mono_line")))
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
                .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(t!("hire.drop_title")))
                .child(div().text_size(px(13.0)).text_center().text_color(theme.muted_foreground).child(t!("hire.drop_line")))
                .child(probed(
                    "onboard-upload",
                    ghost("onboard-upload", t!("hire.choose_file")).on_click(cx.listener(|this, _, window, cx| {
                        this.upload_portrait(|this| &mut this.new_fox.portrait, window, cx)
                    })),
                ))
                .when_some(self.new_fox.portrait.error.clone(), |this, error| {
                    this.child(div().text_xs().text_color(theme.destructive).child(error))
                })
                .into_any_element(),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(tab("onboard-tab-foxes", t!("hire.foxes").into_owned(), FaceTab::Foxes))
                    .child(tab("onboard-tab-monogram", t!("hire.monogram").into_owned(), FaceTab::Monogram))
                    .child(tab("onboard-tab-upload", t!("hire.upload").into_owned(), FaceTab::Upload))
                    .child(div().flex_1())
                    .child(probed(
                        "onboard-shuffle",
                        Tooltip::new("onboard-shuffle-tip", t!("hire.surprise")).trigger(
                            div()
                                .id("onboard-shuffle")
                                .size(px(36.0))
                                .rounded(px(10.0))
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(gpui::rgb(0x1c1c1f)))
                                .active(|style| style.opacity(0.8))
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
            .child(body)
            .into_any_element()
    }

    fn onboard_face(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.hire.onboard;
        let more = ui.more;
        let swatches = TINTS.iter().enumerate().map(|(ix, (name, hex))| {
            let on = ui.tint == ix;
            probed(
                format!("onboard-tint-{ix}"),
                Tooltip::new(("onboard-tint-tip", ix), t!(tint_key(name))).trigger(
                    div()
                        .id(("onboard-tint", ix))
                        .size(px(34.0))
                        .rounded_full()
                        .border_2()
                        .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                        .p(px(3.0))
                        .cursor_pointer()
                        .when(!on, |this| this.hover(|style| style.border_color(gpui::rgb(0x5a5a5e))))
                        .active(|style| style.opacity(0.8))
                        .child(div().size_full().rounded_full().bg(gpui::rgb(*hex)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hire.onboard.tint = ix;
                            cx.notify();
                        })),
                ),
            )
        }).collect::<Vec<_>>();
        let name = ui.name.read(cx).text().trim().to_string();
        let label = if self.new_fox.busy {
            t!("hire.hiring").into_owned()
        } else if name.is_empty() {
            t!("hire.hire_bot").into_owned()
        } else {
            t!("hire.hire_name", name = name).into_owned()
        };
        let body = if more { self.hire_more(theme, cx) } else { self.onboard_faces(theme, cx) };
        // The picker card sizes to its rows; the colors, the switches and any error follow it, and
        // all of it scrolls when the window is short. The rest of the form scrolls on its own.
        let picker = div()
            .flex()
            .flex_col()
            .p(px(14.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(gpui::rgb(0x2a2a2d))
            .bg(gpui::rgb(0x0f0f11))
            .when(more, |this| this.flex_1().min_h_0())
            .when(!more, |this| this.flex_none())
            .child(body);
        let middle = div()
            .id("onboard-face-body")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .when(!more, |this| this.overflow_y_scroll())
            .child(picker)
            .when(!more && ui.tab != FaceTab::Upload, |this| {
                this.child(div().flex_none().flex().flex_wrap().justify_between().gap_2().px_1().children(swatches))
            })
            // Your OK for its agent's folder trust, given once here (see `trust_toggle`).
            .when_some(
                self.agents.spec(&self.hire_agent_id()).filter(|spec| spec.caps.folder_trust != loomfox_core::agents::FolderTrust::None),
                |this, spec| {
                    this.child(div().flex_none().px_1().child(super::hire_page::trust_toggle(
                        "onboard-trust-folders",
                        self.hire.grants.trust_folders,
                        &name,
                        &spec.name,
                        theme,
                        cx.listener(|this, on: &bool, _, cx| {
                            this.hire.grants.trust_folders = *on;
                            cx.notify();
                        }),
                    )))
                },
            )
            // On while the full form is hidden: said here, with its switch, so it's never on unseen.
            .when(!more && self.hire.grants.use_user_setup, |this| {
                this.child(div().flex_none().px_1().child(super::hire_page::user_setup_toggle(
                    "onboard-user-setup",
                    true,
                    theme,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.hire.grants.use_user_setup = *on;
                        cx.notify();
                    }),
                )))
            })
            .when_some(self.new_fox.error.clone(), |this, error| {
                this.child(probed("onboard-error", div().text_xs().text_color(theme.destructive).child(error)))
            });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_4()
            .child(Self::onboard_heading(t!("hire.face_title").into_owned(), t!(if more { "hire.more_line" } else { "hire.face_line" }).into_owned(), theme))
            .child(middle)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_3()
                    .child(div().mr_auto().child(steps(2, theme)))
                    .child(div().flex().flex_none().items_center().gap_3().child(probed(
                        "onboard-customize",
                        link("onboard-customize", if more { t!("hire.pick_face") } else { t!("hire.customize") }, theme).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.hire.onboard.more = !more;
                                this.hire.onboard.stepped(0.0);
                                cx.notify();
                            },
                        )),
                    ))
                    .child(probed(
                        "onboard-back",
                        ghost("onboard-back", t!("hire.back")).on_click(cx.listener(|this, _, window, cx| this.onboard_back(window, cx))),
                    ))
                    .child(probed(
                        "hire-save",
                        probed(
                            "onboard-hire",
                            pill_button("onboard-hire", label, false, {
                                let this = cx.entity().downgrade();
                                move |_, window, cx| {
                                    let _ = this.update(cx, |this, cx| this.onboard_hire(window, cx));
                                }
                            })
                            .when(self.new_fox.busy, |this| this.opacity(0.6).cursor_default()),
                        ),
                    ))),
            )
            .into_any_element()
    }
}

/// The picked tile, its orange ring fading in as it is picked.
fn selected(tile: gpui::Stateful<gpui::Div>, id: (&'static str, usize), cx: &gpui::App) -> AnyElement {
    tile.with_animation(id, motion::enter(cx), |this, t| {
        let mut ring = brand::fox_orange();
        ring.a *= t;
        this.border_color(ring)
    })
    .into_any_element()
}

/// Whether Return (or ⌘↵) on Make it yours hires: only once you've touched the dialog.
fn face_enter_hires(armed: bool) -> bool {
    armed
}

/// Whether a key arms Make it yours: typing in its fields does; keys on the dialog's own focus
/// (it came up by itself) and Return never do.
fn key_arms(key: &str, on_dialog: bool) -> bool {
    key != "enter" && !on_dialog
}

/// A tint's name key ("Apricot" → `hire.tint_apricot`).
fn tint_key(name: &str) -> String {
    format!("hire.tint_{}", name.to_lowercase())
}

fn preview_title(text: String) -> gpui::Div {
    div().text_size(px(28.0)).font_weight(FontWeight::BOLD).text_color(brand::cream()).text_center().child(text)
}

fn preview_about(text: String, theme: &Theme) -> gpui::Div {
    div().text_size(px(15.0)).line_height(px(23.0)).text_color(theme.muted_foreground).text_center().child(text)
}

/// A preview with no template: a dashed tile with `glyph`, a title and a line.
fn blank_preview(glyph: &'static [u8], title: String, about: String, theme: &Theme) -> AnyElement {
    div()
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
                .child(icon(glyph).size(px(56.0)).text_color(theme.muted_foreground)),
        )
        .child(preview_title(title))
        .child(preview_about(about, theme))
        .into_any_element()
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
    fn a_plain_return_hires_only_after_you_touch_the_dialog() {
        assert!(!face_enter_hires(false), "opened by a chat: Return you meant for the chat");
        assert!(face_enter_hires(true));
    }

    #[test]
    fn a_dialog_that_came_up_by_itself_is_not_armed_by_typing() {
        // A chat answer or a finished draft puts focus on the dialog itself: letters, Return
        // and ⌘↵ typed for something else never arm it, so they never hire.
        for key in ["a", "enter", "space", "tab"] {
            assert!(!key_arms(key, true), "{key} on the held dialog");
        }
        assert!(key_arms("a", false), "typing in its fields arms it");
        assert!(!key_arms("enter", false));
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
