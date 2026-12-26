use gpui::{
    div, point, prelude::*, px, AnimationExt, App, BoxShadow, ElementId, Hsla, Interpolate, SpringAnimation,
    SpringConfig, Window,
};

use crate::ios::kit::{is_dark, system};
use crate::theme::ActiveTheme;

type ToggleHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

/// UISwitch's slide: quick, with a touch of overshoot.
const SLIDE: SpringConfig = SpringConfig::new(520.0, 38.0, 1.0);

/// The iOS toggle: a 51x31 track with a white 27pt thumb. The parent owns `on` and updates it in
/// `on_toggle`. Green when on, like UISwitch; `tint` uses another color, such as the theme's primary.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    disabled: bool,
    tint: Option<Hsla>,
    haptics: bool,
    on_toggle: Option<ToggleHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self { id: id.into(), on, disabled: false, tint: None, haptics: true, on_toggle: None }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The track color when on. Defaults to iOS system green.
    pub fn tint(mut self, color: impl Into<Hsla>) -> Self {
        self.tint = Some(color.into());
        self
    }

    /// Plays a light tap as it flips, as UISwitch does, through `crate::ui::haptics`. On by
    /// default.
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
        let theme = cx.theme();
        let on = self.on;
        let haptics = self.haptics;
        let track_on = self.tint.unwrap_or_else(system::green);
        // UISwitch's off track: systemFill.
        let track_off = if is_dark(theme) {
            theme.foreground.opacity(0.16)
        } else {
            theme.foreground.opacity(0.09)
        };
        let (width, height, thumb, inset) = (px(51.0), px(31.0), px(27.0), px(2.0));
        let travel = width - thumb - inset * 2.0;

        // Loomfox: noted for the Simulator screen tests.
        let probe = crate::probe::target(|| format!("{}-{}", self.id, if on { "on" } else { "off" }));
        div()
            .id(self.id)
            .flex_none()
            // A 44pt-tall hit area around the 31pt track.
            .py(px(6.5))
            .when(self.disabled, |this| this.opacity(0.4))
            .child(
                div()
                    .w(width)
                    .h(height)
                    .flex()
                    .items_center()
                    .px(inset)
                    .rounded_full()
                    .with_spring("ios-switch", SpringAnimation::new(SLIDE).to(on), move |this, phase| {
                        let t = phase.interpolate(0.0, 1.0);
                        this.bg(Hsla::interpolate(track_off, track_on, t.clamp(0.0, 1.0))).child(
                            div()
                                .flex_none()
                                .ml(travel * t)
                                .size(thumb)
                                .rounded_full()
                                .bg(gpui::white())
                                .shadow(vec![
                                    BoxShadow {
                                        color: gpui::black().opacity(0.15),
                                        offset: point(px(0.), px(3.)),
                                        blur_radius: px(8.),
                                        spread_radius: px(0.),
                                        inset: false,
                                    },
                                    BoxShadow {
                                        color: gpui::black().opacity(0.06),
                                        offset: point(px(0.), px(3.)),
                                        blur_radius: px(1.),
                                        spread_radius: px(0.),
                                        inset: false,
                                    },
                                ]),
                        )
                    }),
            )
            .children(probe)
            .when_some(self.on_toggle.filter(|_| !self.disabled), |this, handler| {
                this.cursor_pointer().on_click(move |_, window, cx| {
                    if haptics {
                        crate::ui::haptics::toggle(!on, cx);
                    }
                    handler(&!on, window, cx)
                })
            })
    }
}
