//! Shared motion primitives for RAM Atlas.
//!
//! Values come from gpui-component's semantic `MotionTokens` so the app's
//! motion matches the component library it is built on:
//!
//! * enter: 180 ms with the enter curve (strong ease-out)
//! * moving indicators: the 280 ms `spring_move` response (damping 0.85)
//! * switch knobs: the 180 ms `spring_control` response (snappier than the
//!   library's own switch, which uses `spring_move`)
//!
//! Animations built with `with_animation` / `with_spring` automatically honor
//! the system's reduced-motion preference: gpui-base reads Windows' "Animation
//! effects" switch during init and renders a single static state when it is
//! off, so no extra gating is needed here.
//!
//! RAM Atlas never customizes the theme's motion tokens, so
//! `MotionTokens::default()` is the live policy; read `Theme::global(cx)` if
//! the app ever starts overriding them.
use gpui_kit::component::theme::MotionTokens;
use gpui_kit::*;
use std::time::Duration;

/// Distance a page/section rises while fading in. Matches `distance_medium`
/// (0.5 rem) from the design tokens.
const ENTER_RISE: f32 = 8.0;

/// Precision for index-based springs; well below a pixel at these track widths.
const INDEX_EPSILON: f32 = 0.005;

/// Spring used when an indicator travels across the screen.
///
/// Mirrors `MotionTokens::spring_move` (response 280 ms, damping ratio 0.85).
/// gpui-base exposes that token as an opaque `Spring`, while GPUI's element
/// spring API takes physical `SpringConfig` parameters, so the coefficient is
/// derived here from the same response and damping values.
pub(super) fn move_spring() -> SpringConfig {
    spring_config(MotionTokens::default().duration_slow, 0.85)
}

/// Spring used for small control state changes (switch knobs).
///
/// Mirrors `MotionTokens::spring_control` (response 180 ms, no overshoot).
pub(super) fn control_spring() -> SpringConfig {
    spring_config(MotionTokens::default().duration_normal, 1.0)
}

fn spring_config(response: Duration, damping: f32) -> SpringConfig {
    let omega = std::f32::consts::TAU / response.as_secs_f32();
    SpringConfig::new(omega * omega, 2.0 * damping * omega, 1.0)
}

/// One-shot entrance animation: 180 ms, strong ease-out (`easing_enter`).
pub(super) fn enter_animation() -> Animation {
    let tokens = MotionTokens::default();
    let easing = tokens.easing_enter.clone();
    Animation::new(tokens.duration_normal).with_easing(move |progress| easing.sample(progress))
}

/// Fades a page, section, or dialog in while it rises a short distance.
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
        .with_epsilon(INDEX_EPSILON)
}

/// Spring animation for a binary control state (knob left/right).
pub(super) fn control_spring_animation(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(control_spring())
        .to(target)
        .with_epsilon(INDEX_EPSILON)
}
