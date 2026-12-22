//! Agent marks: each tool's own logo (see `assets/agents/SOURCES.md`), used to show which tool a
//! row or tab is. One-colour marks are tinted with the brand colour on a neutral tile; full-colour
//! app icons are drawn as they are. Tools without an official mark, and custom agents, get a
//! letter tile.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Div, FontWeight, Hsla, Image, ImageFormat, ObjectFit, Styled, div, img, prelude::*, px, svg};

use crate::tokens::brand;

enum Logo {
    /// A one-colour mark and its brand colour. Black brand colours are drawn light, since the
    /// tile is dark.
    Mono(&'static [u8], u32),
    /// A full-colour icon, drawn as is.
    Color(&'static [u8], ImageFormat),
}

fn logo(id: &str) -> Option<Logo> {
    // A mode of another agent wears that agent's logo.
    let id = loomfox_agents::catalog::variant_of(id).unwrap_or(id);
    macro_rules! asset {
        ($file:literal) => {
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/agents/", $file))
        };
    }
    Some(match id {
        "claude" => Logo::Mono(asset!("claude.svg"), 0xD97757),
        "codex" => Logo::Mono(asset!("codex.svg"), 0x000000),
        "gemini" => Logo::Mono(asset!("gemini.svg"), 0x8E75B2),
        "cursor-agent" => Logo::Mono(asset!("cursor-agent.svg"), 0x000000),
        "copilot" => Logo::Mono(asset!("copilot.svg"), 0x000000),
        "opencode" => Logo::Mono(asset!("opencode.svg"), 0x000000),
        "qwen" => Logo::Mono(asset!("qwen.svg"), 0x6950EF),
        "grok" => Logo::Mono(asset!("grok.svg"), 0x000000),
        "devin" | "devin-cloud" => Logo::Mono(asset!("devin.svg"), 0x000000),
        "amp" => Logo::Color(asset!("amp.svg"), ImageFormat::Svg),
        "droid" => Logo::Color(asset!("droid.svg"), ImageFormat::Svg),
        "kiro" => Logo::Color(asset!("kiro.svg"), ImageFormat::Svg),
        "goose" => Logo::Color(asset!("goose.svg"), ImageFormat::Svg),
        "aider" => Logo::Color(asset!("aider.png"), ImageFormat::Png),
        _ => return None,
    })
}

thread_local! {
    static IMAGES: RefCell<HashMap<usize, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// The decoded-once image for a full-colour icon, keyed by its bytes' address.
fn image(bytes: &'static [u8], format: ImageFormat) -> Arc<Image> {
    IMAGES.with(|images| {
        images
            .borrow_mut()
            .entry(bytes.as_ptr() as usize)
            .or_insert_with(|| {
                let bytes = if format == ImageFormat::Svg { svg_at(bytes, SVG_ICON_PX) } else { bytes.to_vec() };
                Arc::new(Image::from_bytes(format, bytes))
            })
            .clone()
    })
}

/// The size full-colour SVG icons are drawn at before scaling down: at their own size (Amp's
/// 1024, Kiro's 1200, Goose's 2048 points) they came out blank.
const SVG_ICON_PX: u32 = 128;

/// `svg` with its root element's `width` and `height` set to `px` (its `viewBox` keeps the
/// drawing whole); unchanged when the root has no viewBox to scale by.
fn svg_at(svg: &[u8], px: u32) -> Vec<u8> {
    let text = String::from_utf8_lossy(svg);
    let Some(start) = text.find("<svg") else { return svg.to_vec() };
    let Some(len) = text[start..].find('>') else { return svg.to_vec() };
    let root = &text[start..start + len];
    if !root.contains("viewBox") {
        return svg.to_vec();
    }
    let mut sized = root.to_string();
    for name in ["width", "height"] {
        let key = format!(" {name}=\"");
        if let Some(at) = sized.find(&key) {
            let value = at + key.len();
            if let Some(end) = sized[value..].find('"') {
                sized.replace_range(value..value + end, &px.to_string());
            }
        }
    }
    format!("{}{sized}{}", &text[..start], &text[start + len..]).into_bytes()
}

/// Whether `id` has a logo (rather than a letter tile).
#[cfg(test)]
fn has_logo(id: &str) -> bool {
    logo(id).is_some()
}

/// The agent's mark, `size` points square.
pub fn agent_mark(id: &str, name: &str, size: f32) -> Div {
    let tile = div().flex_none().size(px(size)).flex().items_center().justify_center().rounded(px(size / 4.0));
    let mark = match logo(id) {
        Some(Logo::Mono(data, hex)) => {
            // Near-black brand colours would vanish on the dark tile.
            let color: Hsla = if hex == 0 { gpui::rgb(0xECECEC).into() } else { gpui::rgb(hex).into() };
            tile.bg(brand::panel_raised())
                .border_1()
                .border_color(gpui::rgb(0x3A3A40))
                .child(svg().data(data).size(px(size * 0.66)).text_color(color))
        },
        Some(Logo::Color(bytes, format)) => tile
            .overflow_hidden()
            .child(img(image(bytes, format)).size(px(size)).rounded(px(size / 4.0)).object_fit(ObjectFit::Cover)),
        None => letter_tile(id, name, size),
    };
    if loomfox_agents::catalog::variant_of(id).is_none() {
        return mark;
    }
    // A mode of another agent (Agent Teams): that agent's mark with a small "team" badge.
    let badge = px((size * 0.42).max(7.0));
    div().flex_none().relative().child(mark).child(
        div()
            .absolute()
            .right(px(-2.0))
            .bottom(px(-2.0))
            .size(badge)
            .rounded_full()
            .bg(gpui::rgb(0xD97757))
            .border_1()
            .border_color(brand::panel())
            .flex()
            .items_center()
            .justify_center()
            .child(svg().data(crate::tokens::icons::USERS).size(badge * 0.7).text_color(gpui::rgb(0x1A1A1A))),
    )
}

/// The agent's mark alone, in its brand colour with no tile (beside its name in a line of text:
/// a task's header, its sessions, its turns), `size` points square.
pub fn agent_glyph(id: &str, name: &str, size: f32) -> gpui::AnyElement {
    match logo(id) {
        Some(Logo::Mono(data, hex)) => {
            let color: Hsla = if hex == 0 { gpui::rgb(0xECECEC).into() } else { gpui::rgb(hex).into() };
            svg().data(data).flex_none().size(px(size)).text_color(color).into_any_element()
        },
        _ => agent_mark(id, name, size).into_any_element(),
    }
}

/// Who makes a model, for its mark beside its name: Claude Code's are Anthropic's, Codex's
/// OpenAI's, Gemini CLI's Google's, Grok's xAI's; an agent that runs several makers' models
/// (Cursor Agent) is read from the model's name, and so is a Claude Code or Codex model that
/// isn't its own maker's (an Ollama tag: `qwen3-coder` is nobody's here, `gpt-oss:20b` is
/// OpenAI's). None: no maker known (its agent's mark is used).
pub fn model_maker(agent: &str, model: &str) -> Option<&'static str> {
    let agent = loomfox_agents::catalog::variant_of(agent).unwrap_or(agent);
    let by_name = |model: &str| {
        let model = model.to_ascii_lowercase();
        if ["claude", "sonnet", "opus", "haiku", "fable"].iter().any(|name| model.contains(name)) {
            Some("anthropic")
        } else if model.starts_with("gpt") || model.starts_with("o1") || model.starts_with("o3") || model.starts_with("o4") || model.contains("codex") {
            Some("openai")
        } else if model.contains("gemini") {
            Some("google")
        } else if model.contains("grok") {
            Some("xai")
        } else {
            None
        }
    };
    match agent {
        "claude" if matches!(model.trim(), "" | "default" | "opusplan") => Some("anthropic"),
        "codex" if model.trim().is_empty() => Some("openai"),
        "claude" | "codex" => by_name(model),
        "gemini" => Some("google"),
        "grok" => Some("xai"),
        _ => by_name(model),
    }
}

/// A model maker's one-colour mark ([`model_maker`]), drawn in `color` with no tile, `size`
/// points square (see `assets/agents/SOURCES.md`).
pub fn maker_mark(maker: &str, size: f32, color: Hsla) -> Option<gpui::Svg> {
    macro_rules! asset {
        ($file:literal) => {
            include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/agents/", $file)) as &'static [u8]
        };
    }
    let data = match maker {
        "anthropic" => asset!("anthropic.svg"),
        "openai" => asset!("codex.svg"),
        "google" => asset!("gemini.svg"),
        "xai" => asset!("grok.svg"),
        _ => return None,
    };
    Some(svg().data(data).flex_none().size(px(size)).text_color(color))
}

/// A model's mark beside its name: its maker's, else its agent's own (small, no tile).
pub fn model_mark(agent: &str, agent_name: &str, model: &str, size: f32, color: Hsla) -> gpui::AnyElement {
    match model_maker(agent, model).and_then(|maker| maker_mark(maker, size, color)) {
        Some(mark) => mark.into_any_element(),
        None => agent_mark(agent, agent_name, size).into_any_element(),
    }
}

/// A connector's mark from the built-in connectors list, tinted its brand colour on a dark tile;
/// a custom connector (or one the list lacks) gets a letter tile.
pub fn connector_mark(catalog: &str, name: &str, size: f32) -> Div {
    let Some(entry) = loomfox_core::worker::entry(catalog).filter(|entry| !entry.logo_svg.is_empty()) else {
        return letter_tile(catalog, name, size);
    };
    let hex = u32::from_str_radix(entry.brand_color.trim_start_matches('#'), 16).unwrap_or(0xECECEC);
    let (r, g, b) = ((hex >> 16) & 0xFF, (hex >> 8) & 0xFF, hex & 0xFF);
    // Near-black brand colours (GitHub, Notion) would vanish on the dark tile.
    let dark = r * 299 + g * 587 + b * 114 < 60_000;
    let color: Hsla = gpui::rgb(if dark { 0xECECEC } else { hex }).into();
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size / 4.0))
        .bg(brand::panel_raised())
        .border_1()
        .border_color(gpui::rgb(0x3A3A40))
        .child(svg().data(entry.logo_svg.as_bytes()).size(px(size * 0.6)).text_color(color))
}

/// A connector's mark: its list entry's, found by [`loomfox_core::worker::entry_for`] when it was
/// added by hand, else a letter tile.
pub fn connector_logo(connector: &loomfox_core::worker::Connector, size: f32) -> Div {
    let catalog = loomfox_core::worker::entry_for(connector).map_or(connector.catalog.as_str(), |entry| entry.id.as_str());
    connector_mark(catalog, &connector.name, size)
}

/// An MCP server's mark: the connectors list's, only when its address or package is that
/// service's ([`loomfox_agents::mcp::Server::catalog_id`]); else a letter tile of its name.
pub fn server_logo(server: &loomfox_agents::mcp::Server, size: f32) -> Div {
    match server.catalog_id() {
        Some(catalog) => connector_mark(catalog, &server.display(), size),
        None => letter_tile(&server.name, &server.display(), size),
    }
}

/// A letter tile for a name no list vouches for (a plugin of someone's marketplace).
pub fn letter_mark(id: &str, name: &str, size: f32) -> Div {
    letter_tile(id, name, size)
}

/// The first letter of a name's first two words, skipping marks: "Devin (cloud)" is "DC".
fn letters(name: &str) -> String {
    name.split_whitespace().filter_map(|word| word.chars().find(|c| c.is_alphanumeric())).take(2).collect()
}

fn letter_tile(id: &str, name: &str, size: f32) -> Div {
    const HUES: [u32; 5] = [0x7aa7ff, 0xc792ea, 0x5fd3c4, 0xf2a65a, 0xb4be82];
    let letters = letters(name);
    let hash = id.bytes().fold(0usize, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte as usize));
    let hue: Hsla = gpui::rgb(HUES[hash % HUES.len()]).into();
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size / 4.0))
        .bg(hue.opacity(0.18))
        .border_1()
        .border_color(hue.opacity(0.35))
        .text_color(hue)
        .text_size(px(if letters.chars().count() > 1 { size * 0.5 } else { size * 0.6 }))
        .font_weight(FontWeight::SEMIBOLD)
        .child(letters.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_tile_skips_brackets() {
        assert_eq!(letters("Devin (cloud)"), "Dc");
        assert_eq!(letters("Crush"), "C");
    }

    #[test]
    fn every_builtin_but_crush_has_a_logo() {
        // Crush publishes no mark we may use: it gets the letter tile.
        for spec in loomfox_agents::catalog::builtins() {
            assert_eq!(has_logo(&spec.id), spec.id != "crush", "{}", spec.id);
        }
        assert!(!has_logo("my-custom-agent"));
    }

    /// A model wears its maker's mark: by agent, else (Cursor Agent) by the model's name.
    #[test]
    fn a_model_wears_its_makers_mark() {
        assert_eq!(model_maker("claude", ""), Some("anthropic"));
        assert_eq!(model_maker("claude-teams", "opus"), Some("anthropic"));
        assert_eq!(model_maker("codex", "gpt-5-codex"), Some("openai"));
        assert_eq!(model_maker("gemini", ""), Some("google"));
        assert_eq!(model_maker("grok", ""), Some("xai"));
        assert_eq!(model_maker("cursor-agent", "sonnet-4-thinking"), Some("anthropic"));
        assert_eq!(model_maker("cursor-agent", "gpt-5"), Some("openai"));
        assert_eq!(model_maker("cursor-agent", ""), None);
        // An Ollama tag on Claude Code or Codex isn't Anthropic's or OpenAI's because of the agent.
        assert_eq!(model_maker("claude", "qwen3-coder"), None);
        assert_eq!(model_maker("codex", "hf.co/a/b:Q4_K_M"), None);
        assert_eq!(model_maker("claude", "gpt-oss:20b"), Some("openai"));
        assert_eq!(model_maker("claude", "claude-opus-5-5"), Some("anthropic"));
        for maker in ["anthropic", "openai", "google", "xai"] {
            assert!(maker_mark(maker, 14.0, gpui::black()).is_some(), "{maker}");
        }
    }

    #[test]
    fn large_svg_icons_are_drawn_small() {
        let sized = |svg: &str| String::from_utf8(super::svg_at(svg.as_bytes(), 128)).unwrap();
        assert_eq!(
            sized(r#"<?xml version="1.0"?><svg width="2048" height="2048" viewBox="0 0 2048 2048"><rect/></svg>"#),
            r#"<?xml version="1.0"?><svg width="128" height="128" viewBox="0 0 2048 2048"><rect/></svg>"#
        );
        // No viewBox to scale by (Factory Droid's outer element): left as it is.
        let outer = r#"<svg width="508" height="508"><svg viewBox="0 0 508 508"/></svg>"#;
        assert_eq!(sized(outer), outer);
    }

    #[test]
    fn logo_files_parse() {
        for spec in loomfox_agents::catalog::builtins() {
            match logo(&spec.id) {
                Some(Logo::Mono(data, _)) | Some(Logo::Color(data, ImageFormat::Svg)) => {
                    let text = std::str::from_utf8(data).expect("utf-8 svg");
                    assert!(text.contains("<svg") && text.contains("<path"), "{}", spec.id);
                },
                Some(Logo::Color(data, _)) => {
                    image::load_from_memory(data).expect("decodable image");
                },
                None => {},
            }
        }
    }
}
