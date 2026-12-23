use std::time::Duration;

use gpui::{prelude::*, px, svg, App, Hsla, TimedTransformation, Transformation, Window};

use crate::icons::LOADER;
use crate::theme::ActiveTheme;

/// UIActivityIndicatorView's size.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum ActivitySize {
    /// 20pt, inline with text.
    #[default]
    Medium,
    /// 37pt, alone on a loading screen.
    Large,
}

/// UIActivityIndicatorView: the spinning wheel shown while something loads.
#[derive(IntoElement, Default)]
pub struct ActivityIndicator {
    size: ActivitySize,
    color: Option<Hsla>,
}

impl ActivityIndicator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn size(mut self, size: ActivitySize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }
}

impl RenderOnce for ActivityIndicator {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = match self.size {
            ActivitySize::Medium => 20.0,
            ActivitySize::Large => 37.0,
        };
        let color = self.color.unwrap_or(cx.theme().muted_foreground);
        svg()
            .data(LOADER)
            .flex_none()
            .size(px(size))
            .text_color(color)
            .with_timed_transformation(TimedTransformation::rotation(
                Duration::from_millis(1000),
                Transformation::default(),
            ))
    }
}
