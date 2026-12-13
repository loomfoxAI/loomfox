//! A task's key ("OPN-4") is a name, not code: it is drawn in the UI font beside the text around
//! it, medium weight. Plain Inter figures: tabular ones (tnum) widen the hyphen and read loose. The code font is only for code (branches, paths,
//! commands, hashes). Every place that shows a task key goes through this, so it can't drift.

use gpui::{div, Div, FontWeight, ParentElement, Pixels, SharedString, Styled};

use crate::tokens::fonts;

/// The key as a non-shrinking label of `size`; the caller sets its colour.
pub(crate) fn task_key(id: impl Into<SharedString>, size: Pixels) -> Div {
    div().flex_none().font_family(fonts::SANS).font_weight(FontWeight::MEDIUM).text_size(size).child(id.into())
}