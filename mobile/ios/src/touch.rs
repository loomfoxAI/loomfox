//! Touch support for hyuskui components: safe-area insets, a spring that can follow a finger, and
//! drag / long-press handling. Fingers on iOS and in a phone's browser go through the same gestures,
//! so components that use it work by touch on every platform and keep their mouse behavior.

// Not every app uses every gesture.
#![allow(dead_code)]

use std::{cell::OnceCell, rc::Rc, time::Duration};

use gpui::{
    App, Bounds, DispatchPhase, Edges, ElementId, Entity, Global, Hitbox, LongPressEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SpringConfig, SpringState, TouchDragEvent, TouchPhase, Window,
};

/// Insets that replace the window's safe area, for a host that draws its own status bar and home
/// indicator around the app, such as the docs site's phone frame. Apps leave it unset.
pub struct SafeAreaOverride(pub Edges<Pixels>);

impl Global for SafeAreaOverride {}

/// The safe-area insets to lay out around: the notch or Dynamic Island and status bar at the top,
/// the home indicator at the bottom. Read these instead of `window.insets()` directly.
pub fn safe_area(window: &Window, cx: &App) -> Edges<Pixels> {
    cx.try_global::<SafeAreaOverride>()
        .map(|area| area.0)
        .unwrap_or_else(|| window.insets().safe_area)
}

/// Apple's minimum touch target.
pub const MIN_TAP: f32 = 44.0;

/// Time on GPUI's clock since the first call. GPUI doesn't export its `Instant`.
pub fn clock(cx: &App) -> Duration {
    type SinceEpoch = Box<dyn Fn(&App) -> Duration>;
    thread_local! {
        static SINCE_EPOCH: OnceCell<SinceEpoch> = const { OnceCell::new() };
    }
    SINCE_EPOCH.with(|cell| {
        let since = cell.get_or_init(|| {
            let epoch = cx.background_executor().now();
            Box::new(move |cx: &App| cx.background_executor().now().saturating_duration_since(epoch))
        });
        since(cx)
    })
}

/// UIKit's default spring: critically damped, about half a second.
pub const SPRING: SpringConfig = SpringConfig::new(300.0, 34.6, 1.0);
/// A slightly bouncy spring, for things thrown by a finger.
pub const SPRING_BOUNCY: SpringConfig = SpringConfig::new(300.0, 28.0, 1.0);

/// A value on a spring. It can follow a finger (`follow`) and then be released toward a resting
/// place with the finger's velocity (`release`), the way UIKit hands gestures to animations.
pub struct Motion {
    config: SpringConfig,
    state: SpringState,
    target: f32,
    last: Option<Duration>,
    /// While a finger holds the value, it doesn't move on its own.
    held: bool,
}

impl Motion {
    pub fn new(value: f32) -> Self {
        Self {
            config: SPRING,
            state: SpringState { position: value, velocity: 0.0 },
            target: value,
            last: None,
            held: false,
        }
    }

    pub fn value(&self) -> f32 {
        self.state.position
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Animates to `target`, keeping the current velocity.
    pub fn animate_to(&mut self, target: f32) {
        self.held = false;
        self.target = target;
    }

    pub fn animate_with(&mut self, target: f32, config: SpringConfig) {
        self.config = config;
        self.animate_to(target);
    }

    /// Puts the value somewhere at once, at rest.
    pub fn jump(&mut self, value: f32) {
        self.held = false;
        self.state = SpringState { position: value, velocity: 0.0 };
        self.target = value;
    }

    /// Moves the value with a finger. Call `release` when the finger lifts.
    pub fn follow(&mut self, value: f32, velocity: f32) {
        self.held = true;
        self.state = SpringState { position: value, velocity };
        self.target = value;
    }

    /// Lets go toward `target`, carrying `velocity` (units per second) into the spring.
    pub fn release(&mut self, target: f32, velocity: f32) {
        self.held = false;
        self.state.velocity = velocity;
        self.target = target;
    }

    pub fn is_settled(&self) -> bool {
        self.held || self.config.is_settled(self.state, self.target, 0.5)
    }

    /// Steps the spring to now. Returns whether it is still moving.
    pub fn tick(&mut self, now: Duration) -> bool {
        let dt = self
            .last
            .map(|last| now.saturating_sub(last).as_secs_f32())
            .unwrap_or(0.0)
            .min(1.0 / 20.0);
        self.last = Some(now);
        if self.held {
            return false;
        }
        if self.is_settled() {
            self.state = SpringState { position: self.target, velocity: 0.0 };
            return false;
        }
        if dt > 0.0 {
            self.state = self.config.step(self.state, self.target, dt);
        }
        true
    }
}

/// A [`Motion`] kept across frames under `id`, stepped to now. Returns it and its value, and asks
/// for another frame while it moves.
pub fn use_motion(
    id: impl Into<ElementId>,
    initial: f32,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<Motion>, f32) {
    let motion = window.use_keyed_state(id.into(), cx, |_, _| Motion::new(initial));
    let now = clock(cx);
    let (value, moving) = motion.update(cx, |motion, _| {
        let moving = motion.tick(now);
        (motion.value(), moving)
    });
    if moving {
        window.request_animation_frame();
    }
    (motion, value)
}

/// One step of a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragPhase {
    Start,
    Move,
    /// The finger or button lifted. `velocity` is in pixels per second.
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct DragUpdate {
    pub phase: DragPhase,
    /// How far the pointer has moved since the drag began.
    pub offset: Point<Pixels>,
    /// Where the pointer is, in window coordinates.
    pub position: Point<Pixels>,
    /// Pixels per second at the last move.
    pub velocity: Point<f32>,
}

/// Which input a drag area listens to.
#[derive(Clone, Copy, PartialEq)]
pub enum DragInput {
    /// Fingers and the mouse. A touch that starts inside claims the whole gesture, so it can't
    /// also tap or scroll: use it for handles, not for content.
    TouchAndMouse,
    /// The mouse only, for content a finger moves some other way (such as a horizontal pan).
    Mouse,
    /// Fingers only, for controls that already handle the mouse themselves.
    Touch,
}

const DRAG_SLOP: f32 = 6.0;

#[derive(Default)]
pub struct DragState {
    start: Option<Point<Pixels>>,
    active: bool,
    touch: bool,
    last: Option<(Point<Pixels>, Duration)>,
    velocity: Point<f32>,
}

impl DragState {
    fn sample(&mut self, position: Point<Pixels>, now: Duration) {
        if let Some((last, at)) = self.last {
            let dt = now.saturating_sub(at).as_secs_f32();
            if dt > 0.004 {
                self.velocity = Point {
                    x: (position.x - last.x).as_f32() / dt,
                    y: (position.y - last.y).as_f32() / dt,
                };
            }
        }
        self.last = Some((position, now));
    }

    fn update(&self, phase: DragPhase, position: Point<Pixels>) -> DragUpdate {
        let start = self.start.unwrap_or(position);
        DragUpdate { phase, offset: position - start, position, velocity: self.velocity }
    }
}

type DragHandler = Rc<dyn Fn(DragUpdate, &mut Window, &mut App)>;

/// Where a drag can start. Prefer a [`Hitbox`] (from `window.insert_hitbox` in the canvas's
/// prepaint): then a drag only starts where nothing covers the area, such as a sheet's scrim or a
/// dialog over it. Plain bounds start a drag anywhere inside, covered or not.
#[derive(Clone)]
pub enum DragArea {
    Bounds(Bounds<Pixels>),
    Hitbox(Hitbox),
}

impl From<Bounds<Pixels>> for DragArea {
    fn from(bounds: Bounds<Pixels>) -> Self {
        DragArea::Bounds(bounds)
    }
}

impl From<Hitbox> for DragArea {
    fn from(hitbox: Hitbox) -> Self {
        DragArea::Hitbox(hitbox)
    }
}

impl DragArea {
    fn contains(&self, position: Point<Pixels>, window: &Window) -> bool {
        match self {
            DragArea::Bounds(bounds) => bounds.contains(&position),
            DragArea::Hitbox(hitbox) => hitbox.bounds.contains(&position) && hitbox.is_hovered_at(position, window),
        }
    }
}

/// Listens for drags that begin inside `area`: a [`Hitbox`] inserted in the canvas's prepaint, so
/// that nothing on top of it (a scrim, a dialog) can start a drag here, or plain bounds. Call it
/// from a `canvas` paint callback. `state` keeps the drag across frames; make it with
/// `use_keyed_state`. `exclude` lists areas inside (such as buttons) where a touch should stay a tap.
pub fn listen_for_drag(
    area: impl Into<DragArea>,
    exclude: Vec<Bounds<Pixels>>,
    input: DragInput,
    state: Entity<DragState>,
    handler: impl Fn(DragUpdate, &mut Window, &mut App) + 'static,
    window: &mut Window,
) {
    let handler: DragHandler = Rc::new(handler);
    let area = area.into();
    let starts_here = move |position: Point<Pixels>, window: &Window| {
        area.contains(position, window) && !exclude.iter().any(|excluded| excluded.contains(&position))
    };

    if input != DragInput::Mouse {
        let state = state.clone();
        let handler = handler.clone();
        let starts_here = starts_here.clone();
        window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let now = clock(cx);
            match event.phase {
                TouchPhase::Started => {
                    if !starts_here(event.start_position, window) {
                        return;
                    }
                    window.prevent_default();
                    state.update(cx, |state, _| {
                        *state = DragState {
                            start: Some(event.start_position),
                            active: true,
                            touch: true,
                            ..Default::default()
                        };
                        state.sample(event.position, now);
                    });
                    let update = state.read(cx).update(DragPhase::Start, event.position);
                    handler(update, window, cx);
                }
                TouchPhase::Moved => {
                    if !state.read(cx).touch {
                        return;
                    }
                    let update = state.update(cx, |state, _| {
                        state.sample(event.position, now);
                        state.update(DragPhase::Move, event.position)
                    });
                    handler(update, window, cx);
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    if !state.read(cx).touch {
                        return;
                    }
                    let update = state.update(cx, |state, _| {
                        let update = state.update(DragPhase::End, event.position);
                        *state = DragState::default();
                        update
                    });
                    handler(update, window, cx);
                }
            }
        });
    }

    if input == DragInput::Touch {
        return;
    }
    {
        let state = state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            if starts_here(event.position, window) && !state.read(cx).touch {
                let now = clock(cx);
                state.update(cx, |state, _| {
                    *state = DragState { start: Some(event.position), ..Default::default() };
                    state.sample(event.position, now);
                });
            }
        });
    }
    {
        let state = state.clone();
        let handler = handler.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            let Some(start) = state.read(cx).start.filter(|_| !state.read(cx).touch) else {
                return;
            };
            let now = clock(cx);
            let moved = event.position - start;
            let was_active = state.read(cx).active;
            if !was_active && moved.x.abs().as_f32().max(moved.y.abs().as_f32()) < DRAG_SLOP {
                return;
            }
            let update = state.update(cx, |state, _| {
                state.active = true;
                state.sample(event.position, now);
                state.update(if was_active { DragPhase::Move } else { DragPhase::Start }, event.position)
            });
            handler(update, window, cx);
        });
    }
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if event.button != MouseButton::Left || state.read(cx).touch || state.read(cx).start.is_none() {
            return;
        }
        let active = state.read(cx).active;
        if phase == DispatchPhase::Capture {
            // A drag isn't a click: keep the release from reaching the content's click handlers.
            if active {
                cx.stop_propagation();
                let update = state.update(cx, |state, _| {
                    let update = state.update(DragPhase::End, event.position);
                    *state = DragState::default();
                    update
                });
                handler(update, window, cx);
            } else {
                state.update(cx, |state, _| *state = DragState::default());
            }
        }
    });
}

/// Listens for a held finger that begins inside `bounds` (iOS's long press), and claims it.
/// Call it from a `canvas` paint callback.
pub fn listen_for_touch_long_press(
    bounds: Bounds<Pixels>,
    handler: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    window: &mut Window,
) {
    window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble
            || event.phase != TouchPhase::Started
            || !bounds.contains(&event.start_position)
        {
            return;
        }
        window.prevent_default();
        handler(event.start_position, window, cx);
    });
}

/// Listens for a long press that begins inside `bounds`: a held finger on iOS, or a right-click
/// with the mouse. Call it from a `canvas` paint callback.
pub fn listen_for_long_press(
    bounds: Bounds<Pixels>,
    handler: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    window: &mut Window,
) {
    let handler = Rc::new(handler);
    {
        let handler = handler.clone();
        listen_for_touch_long_press(bounds, move |position, window, cx| handler(position, window, cx), window);
    }
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Right
            && bounds.contains(&event.position)
        {
            cx.stop_propagation();
            handler(event.position, window, cx);
        }
    });
}
