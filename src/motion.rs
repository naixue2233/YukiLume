//! Shared motion primitives for YukiLume.
//!
//! Dialogs and switches follow the theme defaults. Navigation uses a
//! shorter curve to stay responsive when users switch views repeatedly.
//!
//! * pages: short, partial fade on a stationary surface; dialogs use the full enter curve
//! * moving indicators: interruptible, nearly critically damped
//! * switch knobs: the 180 ms `spring_control` response (snappier than the
//!   library's own switch, which uses `spring_move`)
//!
//! Animations built with `with_animation` / `with_spring` automatically honor
//! the system's reduced-motion preference: gpui-base reads Windows' "Animation
//! effects" switch during init and renders a single static state when it is
//! off, so no extra gating is needed here.
//!
//! YukiLume never customizes the theme's motion tokens, so
//! `MotionTokens::default()` is the live policy; read `Theme::global(cx)` if
//! the app ever starts overriding them.
use gpui_kit::component::theme::MotionTokens;
use gpui_kit::*;
use std::time::Duration;

// Distance a dialog rises while fading in. Matches `distance_medium`
// (0.5 rem) from the design tokens.
thread_local! {static SPEED:std::cell::Cell<u8>=const{std::cell::Cell::new(1)};}
pub fn set_speed(v: u8) {
    SPEED.set(v.min(3));
}
fn factor() -> f32 {
    [0.52, 1., 1.45, 0.][SPEED.get() as usize]
}
fn duration(d: Duration) -> Duration {
    d.mul_f32(factor()).max(Duration::from_millis(1))
}

const ENTER_RISE: f32 = 8.0;

/// Precision for index-based springs; well below a pixel at these track widths.
const INDEX_EPSILON: f32 = 0.005;

/// Follow the current velocity through repeated clicks without a visible bounce.
pub(super) fn move_spring() -> SpringConfig {
    spring_config(Duration::from_millis(230), 0.96)
}

/// Spring used for small control state changes (switch knobs).
///
/// Mirrors `MotionTokens::spring_control` (response 180 ms, no overshoot).
pub(super) fn control_spring() -> SpringConfig {
    spring_config(MotionTokens::default().duration_normal, 1.0)
}

fn spring_config(response: Duration, damping: f32) -> SpringConfig {
    let omega = std::f32::consts::TAU / duration(response).as_secs_f32().max(0.065);
    SpringConfig::new(omega * omega, 2.0 * damping * omega, 1.0)
}

/// One-shot entrance animation: 180 ms, strong ease-out (`easing_enter`).
pub(super) fn enter_animation() -> Animation {
    let tokens = MotionTokens::default();
    let easing = tokens.easing_enter.clone();
    Animation::new(duration(tokens.duration_normal)).with_easing(move |progress| {
        if factor() == 0. {
            1.
        } else {
            easing.sample(progress)
        }
    })
}

/// Keep the new content visible on the very first frame. Avoid moving the
/// window chrome or changing layout dimensions during rapid navigation.
pub(super) fn page(id: impl Into<ElementId>, element: Div) -> AnimationElement<Div> {
    let enter = Animation::new(duration(Duration::from_millis(165))).with_easing(|t| {
        if factor() == 0. {
            1.
        } else {
            1.0 - (1.0 - t).powi(3)
        }
    });
    element.with_animation(id, enter, |this, t| {
        this.opacity(0.80 + 0.20 * t)
            .relative()
            .top(px(4. * (1. - t)))
    })
}

/// Dialogs keep their more distinct entrance.
///
/// The animation is keyed by `id`: give the same logical destination a stable
/// id so it animates once on mount/change, and a fresh id when the user
/// switches to different content. Reduced motion resolves to the final frame.
pub(super) fn enter(id: impl Into<ElementId>, element: Div) -> AnimationElement<Div> {
    element.with_animation(id, enter_animation(), |this, delta| {
        this.opacity(delta)
            .relative()
            .top(px(ENTER_RISE * (1.0 - delta)))
    })
}

/// Spring animation for an index-valued indicator (0-based track position).
pub(super) fn index_spring(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(move_spring())
        .to(target)
        .with_epsilon(if factor() == 0. { 1e6 } else { INDEX_EPSILON })
}

/// Spring animation for a binary control state (knob left/right).
pub(super) fn control_spring_animation(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(control_spring())
        .to(target)
        .with_epsilon(if factor() == 0. { 1e6 } else { INDEX_EPSILON })
}

/// Frame scheduling is confined to short, visible transitions. No timer runs
/// between samples, or when Windows animation effects are disabled.
pub fn phase(start: std::time::Instant, ms: f32, w: &mut Window, cx: &App) -> f32 {
    if factor() == 0. {
        return 1.;
    }
    let t = start.elapsed().as_secs_f32() * 1000. / (ms * factor());
    if t >= 1. || cx.reduce_motion() {
        return 1.;
    }
    w.request_animation_frame();
    1. - (1. - t).powi(3)
}

pub struct Sidebar {
    pub from: f32,
    pub start: std::time::Instant,
}
impl Sidebar {
    pub fn width(&self, target: f32, w: &mut Window, cx: &App) -> f32 {
        self.from + (target - self.from) * phase(self.start, 210., w, cx)
    }
}

pub struct Reveal {
    pub origin: Point<Pixels>,
    pub start: std::time::Instant,
}
impl Reveal {
    pub fn layer(&self, s: Size<Pixels>, t: f32, dark: bool) -> Div {
        let x = f32::from(self.origin.x).clamp(0., s.width.into());
        let y = f32::from(self.origin.y).clamp(0., s.height.into());
        let radius = x
            .max(f32::from(s.width) - x)
            .hypot(y.max(f32::from(s.height) - y));
        let r = (radius + 3.) * t;
        let fade = (1. - t).powi(2);
        let p = crate::shell::colors(dark);
        // A concentric translucent wash lets text remain legible through the
        // switch. It is non-interactive and never captures the desktop.
        let ring = |rad: f32| {
            div()
                .absolute()
                .left(px(x - rad))
                .top(px(y - rad))
                .size(px(2. * rad))
                .rounded_full()
        };
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(
                ring(radius + 2.)
                    .border(px(radius + 2. - r))
                    .border_color(crate::shell::colors(!dark).body.opacity(0.38 * fade)),
            )
            .child(
                ring(r)
                    .bg(p.accent.opacity(0.075 * (1. - t)))
                    .border_2()
                    .border_color(p.accent.opacity(0.18 * fade)),
            )
    }
}
