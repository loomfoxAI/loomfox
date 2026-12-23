use gpui::{
    div, img, prelude::*, px, svg, AnyElement, App, Hsla, Pixels, SharedString, SharedUri, Window,
};

use crate::theme::ActiveTheme;

/// `Sm` 24px, `Default` 32px, `Lg` 40px, or any size in pixels: `.size(px(48.0))`.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum AvatarSize {
    Sm,
    #[default]
    Default,
    Lg,
    Custom(Pixels),
}

impl AvatarSize {
    fn pixels(self) -> Pixels {
        match self {
            AvatarSize::Sm => px(24.0),
            AvatarSize::Default => px(32.0),
            AvatarSize::Lg => px(40.0),
            AvatarSize::Custom(size) => size,
        }
    }
}

impl From<Pixels> for AvatarSize {
    fn from(size: Pixels) -> Self {
        AvatarSize::Custom(size)
    }
}

/// shadcn's `ring-2 ring-background` around grouped avatars and the badge, so overlaps read as
/// separate faces.
const RING: Pixels = px(2.0);

/// A round image with initials shown while it loads or when it is missing.
#[derive(IntoElement)]
pub struct Avatar {
    src: Option<SharedUri>,
    fallback: SharedString,
    size: AvatarSize,
    badge: Option<Option<Hsla>>,
    badge_icon: Option<&'static [u8]>,
    grayscale: bool,
    radius: Option<Pixels>,
}

impl Avatar {
    pub fn new(fallback: impl Into<SharedString>) -> Self {
        Self {
            src: None,
            fallback: fallback.into(),
            size: AvatarSize::default(),
            badge: None,
            badge_icon: None,
            grayscale: false,
            radius: None,
        }
    }

    pub fn src(mut self, src: impl Into<SharedUri>) -> Self {
        self.src = Some(src.into());
        self
    }

    pub fn size(mut self, size: impl Into<AvatarSize>) -> Self {
        self.size = size.into();
        self
    }

    /// Draws the image in black and white, like shadcn's `grayscale` class on an avatar.
    pub fn grayscale(mut self, grayscale: bool) -> Self {
        self.grayscale = grayscale;
        self
    }

    /// Rounds the corners by `radius` instead of drawing a circle, e.g. `theme.radius_lg()` for
    /// shadcn's `rounded-lg` avatar. The image, fallback and outline follow it; the badge stays
    /// a round dot on the corner.
    pub fn radius(mut self, radius: impl Into<Pixels>) -> Self {
        self.radius = Some(radius.into());
        self
    }

    /// A status dot at the bottom right, in the theme's primary color.
    pub fn badge(mut self) -> Self {
        self.badge = Some(self.badge.flatten());
        self
    }

    /// A status dot in a color of your choosing, e.g. green for "online".
    pub fn badge_color(mut self, color: impl Into<Hsla>) -> Self {
        self.badge = Some(Some(color.into()));
        self
    }

    /// An 8px icon inside the badge, such as a plus, drawn in the primary foreground color.
    /// Small avatars hide it, like shadcn: their 8px dot has no room for it.
    pub fn badge_icon(mut self, svg: &'static [u8]) -> Self {
        self.badge = Some(self.badge.flatten());
        self.badge_icon = Some(svg);
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg, ring, primary, primary_fg, border) = (
            theme.muted,
            theme.muted_foreground,
            theme.background,
            theme.primary,
            theme.primary_foreground,
            theme.border,
        );
        let dark = theme.background.l < 0.5;
        let size = self.size.pixels();
        // A radius of half the size or more is a circle, shadcn's default `rounded-full`.
        let corner = self.radius.unwrap_or(size / 2.0);
        let initials = self.fallback;
        let text_small = size < px(28.0);
        let fallback = move || {
            // GPUI's overflow_hidden does not clip to rounded corners, so round the fill too.
            div()
                .size_full()
                .rounded(corner)
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .text_color(fg)
                .map(|this| if text_small { this.text_xs() } else { this.text_sm() })
                .child(initials.clone())
                .into_any_element()
        };

        // shadcn outlines every avatar with a 1px `border-border` that blends `darken` in light
        // mode and `lighten` in dark mode. Over the fallback fill and over any image in dark
        // mode that blend equals plain `border`. GPUI can't blend over a light image, so a 10%
        // black line stands in: invisible on dark edges, the border gray on white ones.
        let outline = if self.src.is_some() && !dark {
            gpui::black().opacity(0.1)
        } else {
            border
        };

        let face = div()
            .size_full()
            .rounded(corner)
            .overflow_hidden()
            .map(|this| match self.src {
                Some(src) => this.child(
                    img(src)
                        .size_full()
                        .rounded(corner)
                        .grayscale(self.grayscale)
                        .with_fallback(fallback),
                ),
                None => this.child(fallback()),
            });

        div()
            .relative()
            .size(size)
            .flex_none()
            .child(face)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(corner)
                    .border_1()
                    .border_color(outline),
            )
            .when_some(self.badge, |this, color| {
                let (dot, icon) = match self.size {
                    AvatarSize::Sm => (px(8.0), None),
                    AvatarSize::Default => (px(10.0), self.badge_icon),
                    AvatarSize::Lg => (px(12.0), self.badge_icon),
                    AvatarSize::Custom(size) => (
                        px((size.as_f32() * 0.3125).round().max(8.0)),
                        self.badge_icon.filter(|_| size >= px(32.0)),
                    ),
                };
                // The dot sits flush with the avatar's bottom right corner and its ring spills
                // past the edge, like shadcn's `right-0 bottom-0 ring-2`.
                this.child(
                    div()
                        .absolute()
                        .right(-RING)
                        .bottom(-RING)
                        .size(dot + RING * 2.0)
                        .rounded_full()
                        .bg(ring)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(dot)
                                .rounded_full()
                                .bg(color.unwrap_or(primary))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when_some(icon, |this, icon| {
                                    this.child(
                                        svg().data(icon).size(px(8.0)).text_color(primary_fg),
                                    )
                                }),
                        ),
                )
            })
    }
}

/// Avatars that overlap left to right, each ringed in the background color, with an optional
/// "+N" bubble at the end for the people not shown.
#[derive(IntoElement, Default)]
pub struct AvatarGroup {
    avatars: Vec<AnyElement>,
    count: Option<SharedString>,
    count_icon: Option<&'static [u8]>,
    size: AvatarSize,
}

impl AvatarGroup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Size of the "+N" bubble; match it to the avatars' size.
    pub fn size(mut self, size: impl Into<AvatarSize>) -> Self {
        self.size = size.into();
        self
    }

    /// Shows `+count` after the avatars.
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(format!("+{count}").into());
        self
    }

    /// Any label in the count bubble, e.g. "99+".
    pub fn count_label(mut self, label: impl Into<SharedString>) -> Self {
        self.count = Some(label.into());
        self
    }

    /// An icon in the count bubble instead of a label, such as a plus to invite more people.
    pub fn count_icon(mut self, svg: &'static [u8]) -> Self {
        self.count_icon = Some(svg);
        self
    }
}

impl ParentElement for AvatarGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.avatars.extend(elements);
    }
}

impl RenderOnce for AvatarGroup {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ring, muted, muted_fg) = (theme.background, theme.muted, theme.muted_foreground);
        let size = self.size.pixels();
        // shadcn's -space-x-2: each avatar overlaps the previous one by 8px.
        let overlap = px(-8.0) - RING;

        // The ring is a box-shadow in CSS and takes no space, so the negative margin cancels
        // the padding that draws it here: the group lays out exactly like the bare avatars.
        let ringed = move |ix: usize, child: AnyElement| {
            div()
                .flex_none()
                .rounded_full()
                .m(-RING)
                .p(RING)
                .bg(ring)
                .when(ix > 0, |this| this.ml(overlap))
                .child(child)
        };

        let mut items: Vec<AnyElement> = self
            .avatars
            .into_iter()
            .enumerate()
            .map(|(ix, child)| ringed(ix, child).into_any_element())
            .collect();
        if self.count.is_some() || self.count_icon.is_some() {
            let icon_size = match self.size {
                AvatarSize::Sm => px(12.0),
                AvatarSize::Lg => px(20.0),
                _ => px(16.0),
            };
            let bubble = div()
                .size(size)
                .rounded_full()
                .bg(muted)
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted_fg)
                .text_sm()
                .children(self.count)
                .when_some(self.count_icon, |this, icon| {
                    this.child(svg().data(icon).size(icon_size).text_color(muted_fg))
                })
                .into_any_element();
            let ix = items.len();
            items.push(ringed(ix, bubble).into_any_element());
        }

        div().flex().items_center().children(items)
    }
}
