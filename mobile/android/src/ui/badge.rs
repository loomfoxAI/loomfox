use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    div, prelude::*, px, AnimationExt, AnyElement, App, ElementId, Entity, FontWeight, Hsla,
    Interpolate, Refineable, SharedString, SpringAnimation, SpringAnimationElement, SpringConfig,
    StyleRefinement, Window,
};

use crate::theme::ActiveTheme;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum BadgeVariant {
    #[default]
    Default,
    Secondary,
    Outline,
    Destructive,
    /// No background or border until hovered.
    Ghost,
    /// Text in the primary color, underlined on hover, like a link.
    Link,
}

/// A small status label. It is `Styled`, so `.bg(...)` and `.text_color(...)` override the
/// variant's colors for custom badges.
#[derive(IntoElement)]
pub struct Badge {
    id: Option<ElementId>,
    label: SharedString,
    variant: BadgeVariant,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    style: StyleRefinement,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            id: None,
            label: label.into(),
            variant: BadgeVariant::default(),
            leading: None,
            trailing: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn variant(mut self, variant: BadgeVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Gives the badge an identity across frames. A `Ghost` badge's hover background then eases
    /// in and out, and the other variants react to hover the way shadcn's badge does when it
    /// is rendered as a link (`[a]:hover:bg-primary/80`). Use it for a clickable badge.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// An element before the label, such as a 12px icon or a small `Spinner`. SVG icons don't
    /// inherit the text color, so give them the badge's text color.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// An element after the label, such as a 12px icon.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }
}

impl Styled for Badge {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Badge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let clear = gpui::transparent_black();
        let muted_fg = theme.muted_foreground;

        // nova's badge colors. Destructive is a 10% tint (20% in dark mode) with red text.
        let dark = theme.background.l < 0.5;
        let (bg, fg) = match self.variant {
            BadgeVariant::Default => (theme.primary, theme.primary_foreground),
            BadgeVariant::Secondary => (theme.secondary, theme.secondary_foreground),
            BadgeVariant::Outline | BadgeVariant::Ghost => (clear, theme.foreground),
            BadgeVariant::Destructive => {
                (theme.destructive.opacity(if dark { 0.2 } else { 0.1 }), theme.destructive)
            }
            BadgeVariant::Link => (clear, theme.primary),
        };
        // Ghost: `hover:bg-muted hover:text-muted-foreground` (`muted/50` in dark mode).
        let hover_bg = if dark { theme.muted.opacity(0.5) } else { theme.muted };
        let ghost = self.variant == BadgeVariant::Ghost;
        let link = self.variant == BadgeVariant::Link;
        // An icon beside the label takes the place of 2px of padding on its side, like
        // `has-data-[icon=inline-start]:pl-1.5`.
        let has_label = !self.label.is_empty();
        let pad_left = if self.leading.is_some() && has_label { px(6.0) } else { px(8.0) };
        let pad_right = if self.trailing.is_some() && has_label { px(6.0) } else { px(8.0) };

        let mut badge = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_1()
            .h(px(20.0))
            .pl(pad_left)
            .pr(pad_right)
            .py(px(2.0))
            // `rounded-4xl`: a pill at this height.
            .rounded(theme.radius_4xl())
            .border_1()
            .border_color(match self.variant {
                BadgeVariant::Outline => theme.border,
                _ => clear,
            })
            .bg(bg)
            .text_color(fg)
            .text_xs()
            .line_height(px(16.0))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .when(link, |this| this.hover(|style| style.underline()));
        let style = self.style;
        // Caller styles go on top of the variant, so a custom `.bg()` wins.
        badge.style().refine(&style);
        let badge = badge.children(self.leading).child(self.label).children(self.trailing);

        // The hovered colors of a clickable badge.
        let (hovered_bg, hovered_fg) = match self.variant {
            BadgeVariant::Default => (theme.primary.opacity(0.8), fg),
            BadgeVariant::Secondary => (theme.secondary.opacity(0.8), fg),
            BadgeVariant::Outline | BadgeVariant::Ghost => (hover_bg, theme.muted_foreground),
            BadgeVariant::Destructive => (theme.destructive.opacity(if dark { 0.3 } else { 0.2 }), fg),
            BadgeVariant::Link => (bg, fg),
        };
        match self.id {
            Some(id) => {
                let key = ElementId::NamedChild(Arc::new(id.clone()), "ease".into());
                let ease = ease_state(key.clone(), window, cx);
                let hovered = ease.read(cx).hovered;
                let paint = Paint {
                    bg: if hovered { hovered_bg } else { bg },
                    fg: if hovered { hovered_fg } else { fg },
                    border: clear,
                };
                let badge = badge.id(id).on_hover(track_hover(&ease));
                ease_to(badge, key, &ease, paint, cx, move |mut this, paint| {
                    this = this.bg(paint.bg).text_color(paint.fg);
                    // Re-applied so a caller's colors still win over the eased ones.
                    this.style().refine(&style);
                    this
                })
                .into_any_element()
            }
            None => badge
                .when(ghost, |this| this.hover(move |style| style.bg(hover_bg).text_color(muted_fg)))
                .into_any_element(),
        }
    }
}

/// shadcn's `transition-colors` (150ms) as a critically damped spring: quick, no overshoot.
const EASE: SpringConfig = SpringConfig::new(900.0, 60.0, 1.0);

/// The colors a control eases between as it is hovered or changes state.
#[derive(Clone, Copy, PartialEq)]
struct Paint {
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
}

impl Paint {
    fn mix(self, to: Self, t: f32) -> Self {
        Self {
            bg: mix(self.bg, to.bg, t),
            fg: mix(self.fg, to.fg, t),
            border: mix(self.border, to.border, t),
        }
    }
}

/// Blends like CSS: a transparent end only fades the other color in or out, rather than
/// passing through a dark gray.
fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let from = if from.a == 0.0 { to.opacity(0.0) } else { from };
    let to = if to.a == 0.0 { from.opacity(0.0) } else { to };
    Hsla::interpolate(from, to, t)
}

/// One control's hover flag and color transition, kept across frames.
#[derive(Default)]
struct Ease {
    hovered: bool,
    /// The colors eased from and to; `None` before the first render.
    from_to: Option<(Paint, Paint)>,
    /// Every new target moves the spring on by one, so an interrupted transition keeps its
    /// velocity; `start` is where the current one began.
    start: f32,
    run: f32,
    /// What the spring painted last and at which position, where the next transition starts.
    shown: Rc<Cell<Option<(Paint, f32)>>>,
}

fn ease_state(key: ElementId, window: &mut Window, cx: &mut App) -> Entity<Ease> {
    window.use_keyed_state(key, cx, |_, _| Ease::default())
}

/// An `on_hover` listener that records hover in `ease`, re-rendering only on a change.
fn track_hover(ease: &Entity<Ease>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let ease = ease.clone();
    move |hovered, _, cx| {
        ease.update(cx, |ease, cx| {
            if ease.hovered != *hovered {
                ease.hovered = *hovered;
                cx.notify();
            }
        })
    }
}

/// Paints `element` with colors easing toward `target` from whatever was showing, like a CSS
/// color transition. A newly mounted element starts at `target`, so nothing fades in on load.
fn ease_to<E: IntoElement + 'static>(
    element: E,
    id: ElementId,
    ease: &Entity<Ease>,
    target: Paint,
    cx: &mut App,
    paint: impl FnOnce(E, Paint) -> E + 'static,
) -> SpringAnimationElement<E> {
    let (from, start, run, shown) = ease.update(cx, |ease, _| {
        match ease.from_to {
            Some((_, to)) if to == target => {}
            Some((_, to)) => {
                let (shown, position) = ease.shown.get().unwrap_or((to, ease.run));
                ease.from_to = Some((shown, target));
                ease.start = position;
                ease.run += 1.0;
            }
            None => ease.from_to = Some((target, target)),
        }
        let from = ease.from_to.map_or(target, |(from, _)| from);
        (from, ease.start, ease.run, ease.shown.clone())
    });
    element.with_spring(id, SpringAnimation::new(EASE).to(run), move |element, position| {
        let span = run - start;
        let t = if span > 0.0 { ((position - start) / span).clamp(0.0, 1.0) } else { 1.0 };
        let now = from.mix(target, t);
        shown.set(Some((now, position)));
        paint(element, now)
    })
}
