use std::time::Duration;

use gpui::{
    prelude::*, px, svg, App, Hsla, Pixels, TimedTransformation, Transformation, Window,
};

use crate::theme::ActiveTheme;
use crate::icons::LOADER_CIRCLE;

/// Tailwind's `animate-spin`: one linear turn per second.
const TURN: Duration = Duration::from_millis(1000);

/// `Sm` 12px, `Md` 16px (shadcn's `size-4`), `Lg` 24px, or any size in pixels: `.size(px(32.0))`.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum SpinnerSize {
    Sm,
    #[default]
    Md,
    Lg,
    Custom(Pixels),
}

impl From<Pixels> for SpinnerSize {
    fn from(size: Pixels) -> Self {
        SpinnerSize::Custom(size)
    }
}

/// A rotating loading indicator. It holds still when the platform asks for reduced motion.
#[derive(IntoElement, Default)]
pub struct Spinner {
    size: SpinnerSize,
    color: Option<Hsla>,
    icon: Option<&'static [u8]>,
}

impl Spinner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn size(mut self, size: impl Into<SpinnerSize>) -> Self {
        self.size = size.into();
        self
    }

    /// Defaults to the theme foreground. Set it to match the surface the spinner sits on,
    /// such as `theme.primary_foreground` inside a primary button.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Spins a different SVG instead of Lucide's `loader-circle`. Draw it in an opaque stroke
    /// or fill; the spinner tints it with its color.
    pub fn icon(mut self, svg: &'static [u8]) -> Self {
        self.icon = Some(svg);
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size: Pixels = match self.size {
            SpinnerSize::Sm => px(12.0),
            SpinnerSize::Md => px(16.0),
            SpinnerSize::Lg => px(24.0),
            SpinnerSize::Custom(size) => size,
        };

        // A timed transformation spins the already-painted sprite each frame instead of
        // re-rendering the view, so a spinner costs nothing while the rest of the UI idles.
        svg()
            .data(self.icon.unwrap_or(LOADER_CIRCLE))
            .flex_none()
            .size(size)
            .text_color(self.color.unwrap_or(cx.theme().foreground))
            .with_timed_transformation(TimedTransformation::rotation(TURN, Transformation::default()))
    }
}
