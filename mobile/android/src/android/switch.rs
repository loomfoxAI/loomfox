use gpui::{
    div, prelude::*, px, AnimationExt, App, ElementId, Hsla, Interpolate, SpringAnimation, SpringConfig, Window,
};

use crate::android::kit::{colors, symbols};
use crate::icons::icon;

type ToggleHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

/// The thumb's slide: quick and settled, like Material's standard spatial motion.
const SLIDE: SpringConfig = SpringConfig::new(700.0, 52.0, 1.0);

const TRACK_WIDTH: f32 = 52.0;
const TRACK_HEIGHT: f32 = 32.0;
const THUMB: f32 = 24.0;
const THUMB_PRESSED: f32 = 28.0;
/// The thumb's center, off and on.
const OFF_CENTER: f32 = 16.0;
const ON_CENTER: f32 = TRACK_WIDTH - 16.0;

/// The Material 3 switch: a 52x32 track whose thumb shows a cross when off and a check when on,
/// and grows while pressed. The parent owns `on` and updates it in `on_toggle`.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    disabled: bool,
    haptics: bool,
    on_toggle: Option<ToggleHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self { id: id.into(), on, disabled: false, haptics: true, on_toggle: None }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Plays Android's toggle haptic as it flips (TOGGLE_ON or TOGGLE_OFF from Android 14),
    /// through `crate::ui::haptics`. On by default.
    pub fn haptics(mut self, haptics: bool) -> Self {
        self.haptics = haptics;
        self
    }

    /// Receives the *next* on value.
    pub fn on_toggle(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let on = self.on;
        let disabled = self.disabled;
        let haptics = self.haptics;
        let group: gpui::SharedString = format!("android-switch-{:?}", self.id).into();

        // Track, track border, thumb and thumb icon, off and on.
        let (track_off, border_off, thumb_off, icon_off) = if disabled {
            (
                c.surface_container_highest.opacity(0.12),
                c.on_surface.opacity(0.12),
                c.on_surface.opacity(0.38),
                c.surface_container_highest.opacity(0.38),
            )
        } else {
            (c.surface_container_highest, c.outline, c.outline, c.surface_container_highest)
        };
        let (track_on, thumb_on, icon_on) = if disabled {
            (c.on_surface.opacity(0.12), c.surface, c.on_surface.opacity(0.38))
        } else {
            (c.primary, c.on_primary, c.primary)
        };
        let layer = if on { c.primary } else { c.on_surface };
        let interactive = !disabled && self.on_toggle.is_some();

        div()
            .id(self.id.clone())
            .group(group.clone())
            .flex_none()
            .relative()
            .w(px(TRACK_WIDTH))
            // A 48dp touch target that lays out as the 32dp track, so rows keep their height.
            .h(px(48.0))
            .my(px(-8.0))
            .flex()
            .items_center()
            .child(
                div()
                    .relative()
                    .w(px(TRACK_WIDTH))
                    .h(px(TRACK_HEIGHT))
                    .with_spring("android-switch", SpringAnimation::new(SLIDE).to(on), {
                        let group = group.clone();
                        move |this, phase| {
                            let t = phase.interpolate(0.0, 1.0);
                            let color_t = t.clamp(0.0, 1.0);
                            let center = OFF_CENTER + (ON_CENTER - OFF_CENTER) * t;
                            let thumb = Hsla::interpolate(thumb_off, thumb_on, color_t);
                            let glyph = if color_t > 0.5 { symbols::CHECK } else { symbols::CLOSE };
                            let glyph_color = if color_t > 0.5 { icon_on } else { icon_off };
                            this.child(
                                // The track. Its 2dp outline fades into the fill as it turns on.
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded_full()
                                    .border_2()
                                    .border_color(Hsla::interpolate(border_off, track_on, color_t))
                                    .bg(Hsla::interpolate(track_off, track_on, color_t)),
                            )
                            .when(interactive, |this| {
                                // The 40dp state layer around the thumb.
                                this.child(
                                    div()
                                        .id("layer")
                                        .absolute()
                                        .left(px(center - 20.0))
                                        .top(px(-4.0))
                                        .size(px(40.0))
                                        .rounded_full()
                                        .group_hover(group.clone(), |s| s.bg(layer.opacity(0.08)))
                                        .group_active(group.clone(), |s| s.bg(layer.opacity(0.10))),
                                )
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left(px(center - THUMB_PRESSED / 2.0))
                                    .top_0()
                                    .w(px(THUMB_PRESSED))
                                    .h(px(TRACK_HEIGHT))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .id("thumb")
                                            .size(px(THUMB))
                                            .rounded_full()
                                            .bg(thumb)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(interactive, |this| {
                                                this.group_active(group.clone(), |s| {
                                                    s.size(px(THUMB_PRESSED))
                                                })
                                            })
                                            .child(icon(glyph).size(px(16.0)).text_color(glyph_color)),
                                    ),
                            )
                        }
                    }),
            )
            .when_some(self.on_toggle.filter(|_| !disabled), |this, handler| {
                this.cursor_pointer().on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if haptics {
                        crate::ui::haptics::toggle(!on, cx);
                    }
                    handler(&!on, window, cx)
                })
            })
    }
}
