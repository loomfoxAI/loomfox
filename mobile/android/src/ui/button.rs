use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    div, point, prelude::*, px, AnimationExt, AnyElement, App, BoxShadow, ClickEvent, ElementId,
    Entity, FocusHandle, FontWeight, Hsla, Interpolate, Pixels, SharedString, SpringAnimation,
    SpringAnimationElement, SpringConfig, Window,
};

use crate::theme::{focus_visible, ActiveTheme, FocusRing};

#[derive(Clone, Copy, Default, PartialEq)]
pub enum ButtonVariant {
    #[default]
    Default,
    Secondary,
    Outline,
    Ghost,
    Destructive,
    /// Text in the primary color with no background, underlined on hover.
    Link,
}

/// shadcn's (base-nova) button sizes. With `icon_only` each is a square of its height, like
/// `icon-xs`, `icon-sm`, `icon` and `icon-lg`.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum ButtonSize {
    /// 24px tall with 12px text, for dense toolbars and inline actions.
    Xs,
    /// 28px tall with 14px text and 12px padding, the small size of shadcn's AI elements (the
    /// rhea style). Pair it with `rounded_full()` for their pill buttons, such as Replay or a
    /// suggestion chip.
    Compact,
    /// 28px tall with 12.8px text.
    Sm,
    /// 32px tall: shadcn's `default`.
    #[default]
    Md,
    /// 36px tall.
    Lg,
}

/// Which shadcn style the button is drawn in.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum ButtonStyle {
    /// base-nova, shadcn's current docs: 28/32/36px sizes, `rounded-lg`, a tinted destructive.
    #[default]
    Nova,
    /// new-york-v4, which shadcn's blocks and charts still render: `Sm` is 32px, `Md` 36px and
    /// `Lg` 40px, with wider padding, `rounded-md`, a shadowed outline and a filled destructive.
    NewYork,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    size: ButtonSize,
    style: ButtonStyle,
    disabled: bool,
    icon_only: bool,
    rounded_full: bool,
    muted: bool,
    expanded: bool,
    full_width: bool,
    height: Option<Pixels>,
    padding_x: Option<Pixels>,
    /// Loomfox: a label size and weight other than the size's own (the phone's 17px buttons).
    label_style: Option<(Pixels, FontWeight)>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    focus_handle: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::default(),
            size: ButtonSize::default(),
            style: ButtonStyle::default(),
            disabled: false,
            icon_only: false,
            rounded_full: false,
            muted: false,
            expanded: false,
            full_width: false,
            height: None,
            padding_x: None,
            label_style: None,
            leading: None,
            trailing: None,
            focus_handle: None,
            on_click: None,
        }
    }

    /// Loomfox: draws the label at `size` and `weight` instead of the size's own.
    pub fn label_size(mut self, size: impl Into<Pixels>, weight: FontWeight) -> Self {
        self.label_style = Some((size.into(), weight));
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Draw the button in another shadcn style, such as [`ButtonStyle::NewYork`] for blocks.
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// An element before the label, such as an icon or a `Spinner`. SVG icons don't inherit
    /// the text color, so give them the color of the variant's text.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// An element after the label, such as an arrow icon or a `Kbd` shortcut hint.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    /// Makes the button a square as wide as it is tall, for a lone icon. Pass an empty label
    /// and the icon through `leading`.
    pub fn icon_only(mut self) -> Self {
        self.icon_only = true;
        self
    }

    /// Fully rounded ends, for a pill-shaped button.
    pub fn rounded_full(mut self) -> Self {
        self.rounded_full = true;
        self
    }

    /// Muted text until hovered, for a quiet action inside muted text, like the Restore
    /// button of a checkpoint marker. Only the Outline and Ghost variants use it; on a filled
    /// variant muted text would sit on a colored background, so it is ignored there.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// Marks the button as the trigger of an open menu or popover, like `aria-expanded`:
    /// Outline and Ghost turn muted with foreground text, Secondary keeps its colors.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    /// Stretches the button to its container's width, like `w-full`.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// A height other than the size's, such as the 34px confirm button of a rhea drawer.
    pub fn height(mut self, height: impl Into<Pixels>) -> Self {
        self.height = Some(height.into());
        self
    }

    /// Side padding other than the size's, such as a rhea drawer's 12px.
    pub fn padding_x(mut self, padding: impl Into<Pixels>) -> Self {
        self.padding_x = Some(padding.into());
        self
    }

    /// Focus the button through this handle, from `cx.focus_handle()`, to move focus to it from
    /// code. Without one it keeps its own. A button with an `on_click` is a tab stop, and Enter
    /// or Space clicks it once focused.
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let disabled = self.disabled;
        let link = self.variant == ButtonVariant::Link;
        let clear = gpui::transparent_black();

        // Idle and hovered colors, eased between like shadcn's `transition-all`. Every variant
        // has a 1px border, transparent unless it is drawn, so all sizes measure the same.
        let dark = theme.background.l < 0.5;
        let destructive = self.variant == ButtonVariant::Destructive;
        let new_york = self.style == ButtonStyle::NewYork;
        // new-york-v4's colors: `/90` and `/80` hovers, accent-colored hovers, a filled
        // destructive with white text.
        let new_york_colors = match self.variant {
            ButtonVariant::Default => {
                (theme.primary, theme.primary_foreground, theme.primary.opacity(0.9), theme.primary_foreground, clear)
            }
            ButtonVariant::Secondary => (
                theme.secondary,
                theme.secondary_foreground,
                theme.secondary.opacity(0.8),
                theme.secondary_foreground,
                clear,
            ),
            ButtonVariant::Outline if dark => (
                theme.input.opacity(theme.input.a * 0.3),
                theme.foreground,
                theme.input.opacity(theme.input.a * 0.5),
                theme.foreground,
                theme.input,
            ),
            ButtonVariant::Outline => {
                (theme.background, theme.foreground, theme.accent, theme.accent_foreground, theme.border)
            }
            ButtonVariant::Ghost => (
                clear,
                theme.foreground,
                if dark { theme.accent.opacity(0.5) } else { theme.accent },
                theme.accent_foreground,
                clear,
            ),
            ButtonVariant::Destructive => {
                let fill = if dark { theme.destructive.opacity(0.6) } else { theme.destructive };
                (fill, gpui::white(), fill.opacity(fill.a * 0.9), gpui::white(), clear)
            }
            ButtonVariant::Link => (clear, theme.primary, clear, theme.primary, clear),
        };
        let nova_colors = match self.variant {
            ButtonVariant::Default => (
                theme.primary,
                theme.primary_foreground,
                theme.primary.opacity(0.8),
                theme.primary_foreground,
                clear,
            ),
            // `color-mix(in oklch, var(--secondary), var(--foreground) 5%)`.
            ButtonVariant::Secondary => (
                theme.secondary,
                theme.secondary_foreground,
                theme.secondary.blend(theme.foreground.opacity(0.05)),
                theme.secondary_foreground,
                clear,
            ),
            ButtonVariant::Outline if dark => (
                theme.input.opacity(theme.input.a * 0.3),
                theme.foreground,
                theme.input.opacity(theme.input.a * 0.5),
                theme.foreground,
                theme.input,
            ),
            ButtonVariant::Outline => (
                theme.background,
                theme.foreground,
                theme.muted,
                theme.foreground,
                theme.border,
            ),
            ButtonVariant::Ghost => (
                clear,
                theme.foreground,
                if dark { theme.muted.opacity(0.5) } else { theme.muted },
                theme.foreground,
                clear,
            ),
            ButtonVariant::Destructive => (
                theme.destructive.opacity(if dark { 0.2 } else { 0.1 }),
                theme.destructive,
                theme.destructive.opacity(if dark { 0.3 } else { 0.2 }),
                theme.destructive,
                clear,
            ),
            ButtonVariant::Link => (clear, theme.primary, clear, theme.primary, clear),
        };

        let (bg, fg, hover_bg, hover_fg, border) = if new_york { new_york_colors } else { nova_colors };

        let (height, pad_x) = match (self.style, self.size) {
            (_, ButtonSize::Xs) => (px(24.0), px(8.0)),
            (_, ButtonSize::Compact) => (px(28.0), px(12.0)),
            (ButtonStyle::Nova, ButtonSize::Sm) => (px(28.0), px(10.0)),
            (ButtonStyle::Nova, ButtonSize::Md) => (px(32.0), px(10.0)),
            (ButtonStyle::Nova, ButtonSize::Lg) => (px(36.0), px(10.0)),
            (ButtonStyle::NewYork, ButtonSize::Sm) => (px(32.0), px(12.0)),
            (ButtonStyle::NewYork, ButtonSize::Md) => (px(36.0), px(16.0)),
            (ButtonStyle::NewYork, ButtonSize::Lg) => (px(40.0), px(24.0)),
        };
        // rhea's xs pill pads 10px (`px-2.5`); the square-cornered xs keeps 8px.
        let pad_x = if self.size == ButtonSize::Xs && self.rounded_full { px(10.0) } else { pad_x };
        // An icon beside the label takes the place of some padding on its side, like nova's
        // `has-data-[icon=inline-start]:pl-2` (`pl-1.5` at xs and sm).
        let icon_pad = match self.size {
            ButtonSize::Xs | ButtonSize::Sm => px(6.0),
            ButtonSize::Compact => pad_x,
            ButtonSize::Md | ButtonSize::Lg => px(8.0),
        };
        let has_label = !self.label.is_empty();
        let has_icon = self.leading.is_some() || self.trailing.is_some();
        let (pad_left, pad_right) = if self.icon_only {
            (px(0.0), px(0.0))
        } else if new_york && self.size != ButtonSize::Compact {
            // new-york's `has-[>svg]:px-*` narrows both sides when the button holds an icon.
            let pad = if has_icon {
                match self.size {
                    ButtonSize::Xs => px(6.0),
                    ButtonSize::Sm => px(10.0),
                    ButtonSize::Md => px(12.0),
                    _ => px(16.0),
                }
            } else {
                pad_x
            };
            (pad, pad)
        } else if self.rounded_full {
            (pad_x, pad_x)
        } else {
            (
                if self.leading.is_some() && has_label { icon_pad } else { pad_x },
                if self.trailing.is_some() && has_label { icon_pad } else { pad_x },
            )
        };
        // nova's `rounded-lg`, and `rounded-[min(var(--radius-md),10px|12px)]` at xs and sm.
        let radius = match self.size {
            _ if new_york => theme.radius_md(),
            ButtonSize::Xs => theme.radius_md().min(px(10.0)),
            ButtonSize::Sm => theme.radius_md().min(px(12.0)),
            _ => theme.radius_lg(),
        };
        let muted = self.muted && matches!(self.variant, ButtonVariant::Outline | ButtonVariant::Ghost | ButtonVariant::Link);
        // `aria-expanded:bg-muted aria-expanded:text-foreground` (Secondary already matches).
        let (bg, fg) = if self.expanded && matches!(self.variant, ButtonVariant::Outline | ButtonVariant::Ghost) {
            (if dark && self.variant == ButtonVariant::Ghost { theme.muted.opacity(0.5) } else { theme.muted }, theme.foreground)
        } else {
            (bg, fg)
        };
        let height = self.height.unwrap_or(height);
        let (pad_left, pad_right) = match self.padding_x {
            Some(pad) if !self.icon_only => (pad, pad),
            _ => (pad_left, pad_right),
        };
        let fg = if muted && !self.expanded { theme.muted_foreground } else { fg };
        // Focus draws `border-ring` and a 3px `ring-ring/50` (destructive tints both).
        let (focus_border, focus_ring) = if destructive && new_york {
            (theme.ring, theme.destructive.opacity(if dark { 0.4 } else { 0.2 }))
        } else if destructive {
            (theme.destructive.opacity(0.4), theme.destructive.opacity(if dark { 0.4 } else { 0.2 }))
        } else {
            (theme.ring, theme.ring.opacity(0.5))
        };

        let key = ElementId::NamedChild(Arc::new(self.id.clone()), "ease".into());
        let ease = ease_state(key.clone(), window, cx);
        let hovered = ease.read(cx).hovered && !disabled;
        // Only a button that does something belongs in the Tab order; one used as a trigger
        // for another component leaves the keyboard to that component.
        let focusable = !disabled && self.on_click.is_some();
        let focus = self.focus_handle.unwrap_or_else(|| ease.read(cx).focus.clone()).tab_stop(focusable);
        // Like CSS `:focus-visible`: the ring shows for keyboard use and after the form moves focus
        // here, not after a click.
        let focus_visible = focusable && focus_visible(&focus, window, cx);
        let bg = if hovered { hover_bg } else { bg };
        let target = Paint {
            // GPUI paints a shadow's whole shape, so a ringed button needs an opaque fill.
            bg: if focus_visible && bg.a == 0.0 { theme.background } else { bg },
            fg: if hovered { hover_fg } else { fg },
            border: if focus_visible { focus_border } else { border },
        };

        // Loomfox: noted for the emulator screen tests (debug builds only, see probe.rs).
        crate::probe::say(&self.label);
        let probe = crate::probe::target(|| self.id.to_string());
        let button = div()
            .id(self.id)
            .children(probe)
            .when(focusable, |this| this.track_focus(&focus).end_visible_focus_on_press(&focus, cx))
            .map(|this| {
                let mut shadows = Vec::new();
                // new-york's outline sits on a `shadow-xs`.
                if new_york && self.variant == ButtonVariant::Outline {
                    shadows.push(BoxShadow {
                        color: gpui::black().opacity(0.05),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    });
                }
                if focus_visible {
                    shadows.push(BoxShadow {
                        color: focus_ring,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(3.),
                        inset: false,
                    });
                }
                if shadows.is_empty() { this } else { this.shadow(shadows) }
            })
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .map(|this| match (new_york, self.size) {
                (_, ButtonSize::Xs | ButtonSize::Compact) => this.gap_1(),
                (false, ButtonSize::Sm) => this.gap_1(),
                (true, ButtonSize::Sm) | (false, ButtonSize::Md | ButtonSize::Lg) => this.gap_1p5(),
                (true, ButtonSize::Md | ButtonSize::Lg) => this.gap_2(),
            })
            .h(height)
            .pl(pad_left)
            .pr(pad_right)
            .when(self.icon_only, |this| this.w(height))
            .when(self.full_width, |this| this.w_full())
            .map(|this| {
                if self.rounded_full {
                    this.rounded_full()
                } else {
                    this.rounded(radius)
                }
            })
            .map(|this| match self.size {
                ButtonSize::Xs => this.text_xs().line_height(px(16.0)),
                ButtonSize::Sm if !new_york => this.text_size(px(12.8)).line_height(px(16.0)),
                _ => this.text_sm().line_height(px(20.0)),
            })
            .font_weight(FontWeight::MEDIUM)
            .when_some(self.label_style, |this, (size, weight)| this.text_size(size).line_height(size * 1.3).font_weight(weight))
            .border_1()
            // Tracks hover even while disabled, so the flag is right once it is enabled.
            .on_hover(track_hover(&ease))
            .when(disabled, |this| this.opacity(0.5).cursor_not_allowed())
            .when(!disabled, |this| {
                this.cursor_pointer()
                    // Text decoration can't fade, so a link's underline still snaps on.
                    .when(link, |this| this.hover(|style| style.underline()))
                    // Pressed buttons sink 1px, like shadcn's `active:translate-y-px`. Offsetting
                    // a relative element doesn't move its neighbours.
                    .when(!link, |this| this.active(|style| style.top(px(1.0))))
            })
            .when_some(self.on_click.filter(|_| !disabled), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .children(self.leading)
            // An empty label would still take a gap, pushing a lone icon off center.
            .when(!self.label.is_empty(), |this| this.child(self.label))
            .children(self.trailing);

        ease_to(button, key, &ease, target, cx, |this, paint| {
            this.bg(paint.bg).text_color(paint.fg).border_color(paint.border)
        })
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

/// One control's hover flag, color transition and focus handle, kept across frames: a
/// RenderOnce control is rebuilt every frame, but focus has to stay on the same handle.
struct Ease {
    hovered: bool,
    focus: FocusHandle,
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
    window.use_keyed_state(key, cx, |_, cx| Ease {
        hovered: false,
        focus: cx.focus_handle(),
        from_to: None,
        start: 0.0,
        run: 0.0,
        shown: Rc::default(),
    })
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
