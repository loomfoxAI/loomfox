//! Read-only text you can select and copy: drag across one piece of text or several, double-click
//! for a word, triple-click for a line, ⌘A for every piece in view, ⌘C (or Edit › Copy) for the
//! selected text.
//!
//! A [`TextSelection`] is shared by every selectable piece on screen. Each [`area`] is one scope
//! (a message list, say): a drag that starts in it runs through its pieces in the order they are
//! laid out, and copies them as plain text, one piece per line. Pieces are [`text`] elements:
//! a `StyledText` that paints the selection behind itself. Like Zed's markdown view, the hit
//! testing goes through the text's own layout (`index_for_position`), so wrapped lines, mixed
//! fonts and wide characters land where they are drawn.
//!
//! A piece may have links ([`SelectableText::links`]): ranges that show a pointer and an
//! underline on hover and act on a click. A click is a press and release on the same link with
//! nothing selected, so a drag that starts on a link still selects.
//!
//! A piece may also draw glyphs in its text ([`SelectableText::glyphs`]), each over an
//! [`ICON_ROOM`] the text holds for it: copied text leaves that room out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, CursorStyle, DispatchPhase, Element, ElementId, FocusHandle,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText, TextLayout, Window, div, fill, point,
    prelude::*, px,
};

use crate::tokens::theme::ActiveTheme;

/// The room a glyph drawn in a piece's text takes: two figure spaces and a narrow one, none of
/// which a line breaks at, so the glyph stays with the word after it. Left out of copied text.
pub const ICON_ROOM: &str = "\u{2007}\u{2007}\u{202F}";

/// Where a selection end sits: a byte offset in one piece of one scope.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Spot {
    scope: SharedString,
    key: SharedString,
    offset: usize,
}

struct Piece {
    scope: SharedString,
    key: SharedString,
    text: SharedString,
    layout: TextLayout,
}

#[derive(Default)]
struct State {
    /// This frame's pieces, in layout order.
    pieces: Vec<Piece>,
    /// The scope whose children are being laid out, innermost last.
    current: Vec<SharedString>,
    anchor: Option<Spot>,
    head: Option<Spot>,
    dragging: bool,
    /// The link a press went down on: (piece key, link index). A release on it is a click.
    pressed: Option<(SharedString, usize)>,
    focus: HashMap<SharedString, FocusHandle>,
}

/// The selection over every selectable piece of text in a window. Cheap to clone.
/// A selection end as (piece, byte offset) among a scope's pieces.
type At = (usize, usize);

#[derive(Clone, Default)]
pub struct TextSelection(Rc<RefCell<State>>);

impl TextSelection {
    pub fn new() -> Self {
        Self::default()
    }

    /// `focus` is one of the selection's own: the keys are on the chat's text, clicked to select.
    pub fn owns(&self, focus: &FocusHandle) -> bool {
        self.0.borrow().focus.values().any(|own| own == focus)
    }

    fn focus(&self, scope: &SharedString, cx: &mut App) -> FocusHandle {
        self.0.borrow_mut().focus.entry(scope.clone()).or_insert_with(|| cx.focus_handle()).clone()
    }

    /// The pieces of `scope`, in order, and the selection's ends as (piece, offset), if both
    /// ends are among them.
    fn resolved(&self, scope: &str) -> Option<(Vec<SharedString>, At, At)> {
        let state = self.0.borrow();
        let (anchor, head) = (state.anchor.as_ref()?, state.head.as_ref()?);
        if anchor.scope.as_ref() != scope || head.scope.as_ref() != scope {
            return None;
        }
        let pieces: Vec<&Piece> = state.pieces.iter().filter(|piece| piece.scope.as_ref() == scope).collect();
        let find = |spot: &Spot| {
            pieces.iter().position(|piece| piece.key == spot.key).map(|ix| (ix, spot.offset.min(pieces[ix].text.len())))
        };
        let (a, h) = (find(anchor)?, find(head)?);
        Some((pieces.iter().map(|piece| piece.text.clone()).collect(), a.min(h), a.max(h)))
    }

    /// The selected text, if any is selected.
    fn copied(&self) -> Option<String> {
        let scope = self.0.borrow().anchor.as_ref()?.scope.clone();
        let (texts, start, end) = self.resolved(&scope)?;
        let texts: Vec<&str> = texts.iter().map(|text| text.as_ref()).collect();
        Some(copied_text(&texts, start, end)).filter(|text| !text.is_empty())
    }

    fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.anchor = None;
        state.head = None;
        state.dragging = false;
        state.pressed = None;
    }

    /// Nothing is selected: no ends, or both at one spot.
    fn collapsed(&self) -> bool {
        let state = self.0.borrow();
        state.anchor.is_none() || state.anchor == state.head
    }

    fn select_all(&self, scope: &SharedString) {
        let mut state = self.0.borrow_mut();
        let pieces: Vec<&Piece> = state.pieces.iter().filter(|piece| piece.scope == *scope).collect();
        let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else { return };
        let anchor = Spot { scope: scope.clone(), key: first.key.clone(), offset: 0 };
        let head = Spot { scope: scope.clone(), key: last.key.clone(), offset: last.text.len() };
        state.anchor = Some(anchor);
        state.head = Some(head);
        state.dragging = false;
    }

    /// Where `position` falls among the pieces of `scope`: the piece under it, else the next one
    /// below it (at its start), else the end of the last.
    fn spot_at(&self, scope: &SharedString, position: Point<Pixels>) -> Option<Spot> {
        let state = self.0.borrow();
        let pieces: Vec<&Piece> = state.pieces.iter().filter(|piece| piece.scope == *scope).collect();
        let piece = pieces.iter().find(|piece| position.y <= piece.layout.bounds().bottom()).or(pieces.last())?;
        let offset = match piece.layout.index_for_position(position) {
            Ok(ix) | Err(ix) => ix,
        };
        let offset = if position.y > piece.layout.bounds().bottom() { piece.text.len() } else { offset };
        Some(Spot { scope: scope.clone(), key: piece.key.clone(), offset: offset.min(piece.text.len()) })
    }
}

/// The selected text: from `start` to `end` (piece, byte offset), one piece per line.
pub fn copied_text(texts: &[&str], start: (usize, usize), end: (usize, usize)) -> String {
    let mut out = Vec::new();
    for (ix, text) in texts.iter().enumerate().take(end.0 + 1).skip(start.0) {
        let from = if ix == start.0 { clamp(text, start.1) } else { 0 };
        let to = if ix == end.0 { clamp(text, end.1) } else { text.len() };
        out.push(&text[from..to.max(from)]);
    }
    out.join("\n").replace(ICON_ROOM, "")
}

/// The part of piece `ix` (of `len` bytes) between `start` and `end`.
pub fn piece_range(ix: usize, len: usize, start: (usize, usize), end: (usize, usize)) -> Option<Range<usize>> {
    if ix < start.0 || ix > end.0 {
        return None;
    }
    let from = if ix == start.0 { start.1.min(len) } else { 0 };
    let to = if ix == end.0 { end.1.min(len) } else { len };
    (from < to).then_some(from..to)
}

/// The word at byte `ix`: a run of letters, digits and `_`, or of anything else that isn't
/// a space, or the spaces there.
pub fn word_at(text: &str, ix: usize) -> Range<usize> {
    let ix = clamp(text, ix);
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let Some(here) = text[ix..].chars().next().or_else(|| text[..ix].chars().next_back()) else { return ix..ix };
    if here == '\n' {
        return ix..ix;
    }
    let want = kind(here);
    let same = |c: char| c != '\n' && kind(c) == want;
    let start = text[..ix].char_indices().rev().take_while(|(_, c)| same(*c)).last().map_or(ix, |(at, _)| at);
    let end = text[ix..].char_indices().find(|(_, c)| !same(*c)).map_or(text.len(), |(at, _)| ix + at);
    start..end.max(start)
}

/// The line at byte `ix`, without its newline.
pub fn line_at(text: &str, ix: usize) -> Range<usize> {
    let ix = clamp(text, ix);
    let start = text[..ix].rfind('\n').map_or(0, |at| at + 1);
    let end = text[ix..].find('\n').map_or(text.len(), |at| ix + at);
    start..end
}

/// `ix` moved back onto a character boundary of `text`.
fn clamp(text: &str, ix: usize) -> usize {
    let mut ix = ix.min(text.len());
    while !text.is_char_boundary(ix) {
        ix -= 1;
    }
    ix
}

/// A scope of selectable text: a drag that starts on one of its pieces runs across them all.
/// It takes focus when you select in it, so ⌘C and ⌘A reach it.
pub fn area(selection: &TextSelection, scope: impl Into<SharedString>, child: impl IntoElement, cx: &mut App) -> AnyElement {
    let scope = scope.into();
    let focus = selection.focus(&scope, cx);
    let selected = selection.copied().is_some();
    let (copy, all) = (selection.clone(), selection.clone());
    let all_scope = scope.clone();
    div()
        .id(ElementId::Name(SharedString::from(format!("select-{scope}"))))
        .w_full()
        .track_focus(&focus)
        .when(selected, |this| {
            this.on_action(move |_: &crate::app_menu::CopySelection, _, cx| {
                if let Some(text) = copy.copied() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            })
        })
        .on_action(move |_: &crate::app_menu::SelectAll, window, _| {
            all.select_all(&all_scope);
            window.refresh();
        })
        .child(Scope { scope, selection: selection.clone(), child: child.into_any_element() })
        .into_any_element()
}

/// A piece of selectable text in the nearest [`area`]. `key` names it among the area's pieces,
/// so a selection survives redraws.
pub fn text(selection: &TextSelection, key: impl Into<SharedString>, text: StyledText) -> SelectableText {
    SelectableText { key: key.into(), selection: selection.clone(), text, links: Vec::new(), on_link: None, glyphs: Vec::new() }
}

/// What a click on link `ix` of a piece does.
pub type OnLink = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The link under `position`, as its index in `links`: only on the text itself, not the space
/// after a line's end.
fn link_at(layout: &TextLayout, links: &[(Range<usize>, Hsla)], position: Point<Pixels>) -> Option<usize> {
    let ix = layout.index_for_position(position).ok()?;
    links.iter().position(|(range, _)| range.contains(&ix))
}

struct Scope {
    scope: SharedString,
    selection: TextSelection,
    child: AnyElement,
}

impl Element for Scope {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Laid out as its child is: the scope adds no box of its own.
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        {
            let mut state = self.selection.0.borrow_mut();
            let scope = self.scope.clone();
            state.pieces.retain(|piece| piece.scope != scope);
            state.current.push(scope);
        }
        self.child.prepaint(window, cx);
        self.selection.0.borrow_mut().current.pop();
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        // A left click anywhere drops the selection; a piece under it starts a new one.
        let selection = self.selection.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left && !event.modifiers.shift {
                if selection.0.borrow().anchor.is_some() {
                    window.refresh();
                }
                selection.clear();
            }
        });
        let (selection, scope) = (self.selection.clone(), self.scope.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
            let dragging = {
                let state = selection.0.borrow();
                state.dragging && state.anchor.as_ref().is_some_and(|anchor| anchor.scope == scope)
            };
            if phase != DispatchPhase::Bubble || !dragging {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                selection.0.borrow_mut().dragging = false;
                return;
            }
            if let Some(spot) = selection.spot_at(&scope, event.position) {
                let mut state = selection.0.borrow_mut();
                if state.head.as_ref() != Some(&spot) {
                    state.head = Some(spot);
                    window.refresh();
                }
            }
        });
        // Registered after the posts, so it runs before them: a mouse-up that ends a selection
        // isn't also a click on the post under it.
        let (selection, scope) = (self.selection.clone(), self.scope.clone());
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let mine = selection.0.borrow().anchor.as_ref().is_some_and(|anchor| anchor.scope == scope);
            if !mine {
                return;
            }
            selection.0.borrow_mut().dragging = false;
            if selection.copied().is_some() {
                cx.stop_propagation();
            }
        });
    }
}

/// See [`text`].
pub struct SelectableText {
    key: SharedString,
    selection: TextSelection,
    text: StyledText,
    /// Byte ranges that act on a click, and the colour of their hover underline.
    links: Vec<(Range<usize>, Hsla)>,
    on_link: Option<OnLink>,
    /// Glyphs drawn at byte offsets of the text (each over an [`ICON_ROOM`] there): the offset,
    /// the SVG, its colour and size.
    glyphs: Vec<(usize, &'static [u8], Hsla, Pixels)>,
}

impl SelectableText {
    /// Makes `links` clickable: a click on link `ix` runs `on_click(ix, ..)`.
    pub fn links(mut self, links: Vec<(Range<usize>, Hsla)>, on_click: OnLink) -> Self {
        if !links.is_empty() {
            self.links = links;
            self.on_link = Some(on_click);
        }
        self
    }

    /// Draws each glyph (offset, SVG, colour, size) at its offset, centred on its line.
    pub fn glyphs(mut self, glyphs: Vec<(usize, &'static [u8], Hsla, Pixels)>) -> Self {
        self.glyphs = glyphs;
        self
    }
}

/// Where an SVG is cached by the renderer: by its bytes, as `svg().data(..)` keys it.
fn glyph_path(data: &[u8]) -> SharedString {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    SharedString::from(format!("__binary_svg__{}", hasher.finish()))
}

/// The space between a glyph and the word after it.
const GLYPH_GAP: f32 = 4.0;

/// Each glyph at its offset of `layout`, centred on its line and [`GLYPH_GAP`] before the end
/// of its room, so the gap to its word is the same whatever the room's width in the font.
fn paint_glyphs(glyphs: &[(usize, &'static [u8], Hsla, Pixels)], layout: &TextLayout, window: &mut Window, cx: &App) {
    let line = layout.line_height();
    for (ix, data, color, size) in glyphs {
        let Some(at) = layout.position_for_index(*ix) else { continue };
        let end = layout.position_for_index(*ix + ICON_ROOM.len()).filter(|end| end.y == at.y);
        let x = end.map_or(at.x, |end| (end.x - px(GLYPH_GAP) - *size).max(at.x));
        let spot = Bounds::new(point(x, at.y + (line - *size) / 2.0), gpui::size(*size, *size));
        let _ = window.paint_svg(spot, glyph_path(data), Some(data), gpui::TransformationMatrix::unit(), *color, cx);
    }
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Option<(SharedString, Hitbox)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text.prepaint(id, inspector_id, bounds, state, window, cx);
        let mut shared = self.selection.0.borrow_mut();
        // Outside an area there is nothing to select across: it is plain text.
        let scope = shared.current.last()?.clone();
        let layout = self.text.layout().clone();
        shared.pieces.push(Piece { scope: scope.clone(), key: self.key.clone(), text: layout.text().into(), layout });
        Some((scope, window.insert_hitbox(bounds, HitboxBehavior::Normal)))
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some((scope, hitbox)) = prepaint.take() else {
            self.text.paint(id, inspector_id, bounds, state, &mut (), window, cx);
            paint_glyphs(&self.glyphs, &self.text.layout().clone(), window, cx);
            return;
        };
        let layout = self.text.layout().clone();
        let links = Rc::new(std::mem::take(&mut self.links));
        if let Some((texts, start, end)) = self.selection.resolved(&scope) {
            let ix = self.selection.0.borrow().pieces.iter().filter(|piece| piece.scope == scope).position(|piece| piece.key == self.key);
            if let Some(range) = ix.and_then(|ix| piece_range(ix, texts[ix].len(), start, end)) {
                let color = cx.theme().primary.opacity(0.35);
                for rect in selection_rects(&layout, bounds, &range) {
                    window.paint_quad(fill(rect, color));
                }
            }
        }
        self.text.paint(id, inspector_id, bounds, state, &mut (), window, cx);
        paint_glyphs(&self.glyphs, &layout, window, cx);
        let hovered = if hitbox.is_hovered(window) { link_at(&layout, &links, window.mouse_position()) } else { None };
        if let Some((range, color)) = hovered.and_then(|ix| links.get(ix)) {
            for rect in selection_rects(&layout, bounds, range) {
                let y = rect.bottom() - px(3.0);
                window.paint_quad(fill(Bounds::from_corners(point(rect.left(), y), point(rect.right(), y + px(1.0))), *color));
            }
        }
        window.set_cursor_style(if hovered.is_some() { CursorStyle::PointingHand } else { CursorStyle::IBeam }, &hitbox);
        if let Some(on_link) = self.on_link.clone() {
            let links = links.clone();
            // Moving onto, off or between links redraws, for the pointer and the underline.
            let (moved, moved_hitbox, moved_layout) = (links.clone(), hitbox.clone(), layout.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let now = if moved_hitbox.is_hovered(window) { link_at(&moved_layout, &moved, event.position) } else { None };
                if now != hovered {
                    window.refresh();
                }
            });
            let (selection, key, up_hitbox, up_layout) = (self.selection.clone(), self.key.clone(), hitbox.clone(), layout.clone());
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !up_hitbox.is_hovered(window) {
                    return;
                }
                let Some(ix) = link_at(&up_layout, &links, event.position) else { return };
                let pressed = selection.0.borrow().pressed.clone();
                if pressed.as_ref() != Some(&(key.clone(), ix)) || !selection.collapsed() {
                    return;
                }
                selection.clear();
                // The click is the link's, not the row's under it (a post opens its thread).
                cx.stop_propagation();
                on_link(ix, window, cx);
                window.refresh();
            });
        }

        let (selection, key) = (self.selection.clone(), self.key.clone());
        let links_down = links;
        let focus = self.selection.focus(&scope, cx);
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
                return;
            }
            let text = layout.text();
            let offset = clamp(
                &text,
                match layout.index_for_position(event.position) {
                    Ok(ix) | Err(ix) => ix,
                },
            );
            let spot = |offset| Spot { scope: scope.clone(), key: key.clone(), offset };
            let link = link_at(&layout, &links_down, event.position).filter(|_| event.click_count == 1 && !event.modifiers.shift);
            {
                let mut state = selection.0.borrow_mut();
                state.pressed = link.map(|ix| (key.clone(), ix));
                let extend = event.modifiers.shift && state.anchor.as_ref().is_some_and(|anchor| anchor.scope == scope);
                let range = match event.click_count {
                    _ if extend => None,
                    1 => Some(offset..offset),
                    2 => Some(word_at(&text, offset)),
                    _ => Some(line_at(&text, offset)),
                };
                if let Some(range) = range {
                    state.anchor = Some(spot(range.start));
                    state.head = Some(spot(range.end));
                } else {
                    state.head = Some(spot(offset));
                }
                state.dragging = true;
            }
            window.focus(&focus, cx);
            window.refresh();
        });
    }
}

/// Window rectangles covering `range` of `layout`, one per visual row.
fn selection_rects(layout: &TextLayout, bounds: Bounds<Pixels>, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let (Some(start), Some(end)) = (layout.position_for_index(range.start), layout.position_for_index(range.end)) else {
        return Vec::new();
    };
    let line = layout.line_height();
    let rect = |left: Pixels, top: Pixels, right: Pixels, bottom: Pixels| Bounds::from_corners(point(left, top), point(right, bottom));
    if start.y == end.y {
        return vec![rect(start.x, start.y, end.x.max(start.x + px(1.0)), start.y + line)];
    }
    let mut rects = vec![rect(start.x, start.y, bounds.right(), start.y + line)];
    if end.y > start.y + line {
        rects.push(rect(bounds.left(), start.y + line, bounds.right(), end.y));
    }
    rects.push(rect(bounds.left(), end.y, end.x, end.y + line));
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_part_of_one_piece() {
        assert_eq!(copied_text(&["hello world"], (0, 6), (0, 11)), "world");
        assert_eq!(copied_text(&["hello"], (0, 2), (0, 2)), "");
    }

    #[test]
    fn copies_across_pieces_one_per_line() {
        let texts = ["first post", "second\nwith two lines", "third"];
        assert_eq!(copied_text(&texts, (0, 6), (2, 3)), "post\nsecond\nwith two lines\nthi");
        assert_eq!(copied_text(&texts, (1, 0), (1, 6)), "second");
        // A selection ending at the start of a piece copies an empty last line.
        assert_eq!(copied_text(&texts, (0, 0), (1, 0)), "first post\n");
        let code = ["Run this:", "  cargo test --workspace\n    && echo ok", "Then push."];
        assert_eq!(copied_text(&code, (0, 0), (2, 10)), "Run this:\n  cargo test --workspace\n    && echo ok\nThen push.");
    }

    #[test]
    fn offsets_past_the_end_or_inside_a_character_are_clamped() {
        assert_eq!(copied_text(&["héllo"], (0, 2), (0, 99)), "éllo");
        assert_eq!(copied_text(&["ab", "cd"], (0, 5), (1, 1)), "\nc");
    }

    #[test]
    fn piece_ranges_cover_the_middle_pieces_whole() {
        let (start, end) = ((1, 3), (3, 2));
        assert_eq!(piece_range(0, 10, start, end), None);
        assert_eq!(piece_range(1, 10, start, end), Some(3..10));
        assert_eq!(piece_range(2, 4, start, end), Some(0..4));
        assert_eq!(piece_range(3, 10, start, end), Some(0..2));
        assert_eq!(piece_range(4, 10, start, end), None);
        assert_eq!(piece_range(1, 10, (1, 4), (1, 4)), None);
    }

    #[test]
    fn a_word_is_letters_or_punctuation_or_spaces() {
        let text = "ask @fern-bot about it_now, please";
        assert_eq!(&text[word_at(text, 1)], "ask");
        assert_eq!(&text[word_at(text, 3)], " ");
        assert_eq!(&text[word_at(text, 6)], "fern");
        assert_eq!(&text[word_at(text, 4)], "@");
        assert_eq!(&text[word_at(text, 22)], "it_now");
        assert_eq!(&text[word_at(text, text.len())], "please");
        assert_eq!(&"한국어 텍스트"[word_at("한국어 텍스트", 3)], "한국어");
        let lines = "one\ntwo";
        assert_eq!(&lines[word_at(lines, 4)], "two");
        assert_eq!(word_at(lines, 3), 3..3);
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn a_line_is_between_newlines() {
        let text = "first line\nsecond line\n\nfourth";
        assert_eq!(&text[line_at(text, 3)], "first line");
        assert_eq!(&text[line_at(text, 14)], "second line");
        assert_eq!(&text[line_at(text, 23)], "");
        assert_eq!(&text[line_at(text, text.len())], "fourth");
    }
}
