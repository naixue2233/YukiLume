//! Continuous HSV wheel. The persisted color only changes on pointer release.
use super::*;
use image::{Frame, RgbaImage};
use std::{cell::Cell as BoundsCell, f32::consts::TAU, rc::Rc, sync::OnceLock};

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

impl Hsv {
    fn from_rgb(color: u32, previous_hue: f32) -> Self {
        let component = |shift: u32| ((color >> shift) & 255) as f32 / 255.;
        let (r, g, b) = (component(16), component(8), component(0));
        let v = r.max(g).max(b);
        let span = v - r.min(g).min(b);
        if span == 0. {
            return Self {
                h: previous_hue,
                s: 0.,
                v,
            };
        }
        let h = if v == r {
            (g - b) / span
        } else if v == g {
            2. + (b - r) / span
        } else {
            4. + (r - g) / span
        };
        Self {
            h: h.rem_euclid(6.) / 6.,
            s: span / v,
            v,
        }
    }

    fn rgb(self) -> u32 {
        let light = self.v * (1. - self.s * 0.5);
        let saturation = if light <= 0. || light >= 1. {
            0.
        } else {
            (self.v - light) / light.min(1. - light)
        };
        accent::from_hsl(self.h, saturation, light)
    }

    // Wheel coordinates are relative to the center. The rim has radius 1.
    fn wheel(&mut self, x: f32, y: f32) {
        self.s = x.hypot(y).min(1.);
        if self.s > 0. {
            self.h = (-y).atan2(x).rem_euclid(TAU) / TAU;
        }
        // Make it possible to get back to a color after choosing black.
        if self.v == 0. {
            self.v = 1.;
        }
    }

    fn marker(self) -> (f32, f32) {
        let (sin, cos) = (self.h * TAU).sin_cos();
        ((1. + cos * self.s) * 0.5, (1. - sin * self.s) * 0.5)
    }

    fn update(&mut self, part: Part, x: f32, y: f32) {
        match part {
            Part::Brightness => self.v = x.clamp(0., 1.),
            Part::Wheel => self.wheel(2. * x - 1., 2. * y - 1.),
        }
    }
}

const DIAMETER: u32 = 200;

// Lazily render the full-brightness wheel once at double resolution. Dragging
// only moves the marker and updates the brightness track, never the texture.
fn wheel_image() -> Arc<RenderImage> {
    static IMAGE: OnceLock<Arc<RenderImage>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let size = DIAMETER * 2;
            let radius = size as f32 / 2.;
            let bitmap = RgbaImage::from_fn(size, size, |x, y| {
                let x = x as f32 + 0.5 - radius;
                let y = y as f32 + 0.5 - radius;
                let coverage = (radius + 0.5 - x.hypot(y)).clamp(0., 1.);
                if coverage == 0. {
                    return image::Rgba([0; 4]);
                }
                let mut color = Hsv::default();
                color.wheel(x / radius, y / radius);
                let [_, r, g, b] = color.rgb().to_be_bytes();
                // GPUI expects BGRA frames.
                image::Rgba([b, g, r, (coverage * 255.).round() as u8])
            });
            Arc::new(RenderImage::new([Frame::new(bitmap)]))
        })
        .clone()
}

#[derive(Clone, Copy)]
enum Part {
    Wheel,
    Brightness,
}

#[derive(Clone, Copy)]
struct Drag {
    part: Part,
    bounds: Bounds<Pixels>,
    initial: Hsv,
}

#[derive(Default)]
pub(super) struct Picker {
    pub(super) expanded: bool,
    color: Hsv,
    drag: Option<Drag>,
}

impl Picker {
    pub fn new(hex: &str) -> Self {
        let mut picker = Self::default();
        picker.sync(hex);
        picker
    }
    pub fn sync(&mut self, hex: &str) {
        self.drag = None;
        self.color = Hsv::from_rgb(
            accent::parse_hex(hex).unwrap_or(accent::DEFAULT_CUSTOM),
            self.color.h,
        );
    }
    pub fn value(&self) -> u32 {
        self.color.rgb()
    }
    pub fn active(&self) -> bool {
        self.drag.is_some()
    }
}

impl Atlas {
    pub(super) fn preview_pick(
        &mut self,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.picker.drag else { return };
        let offset = position - drag.bounds.origin;
        let x = offset.x / drag.bounds.size.width;
        let y = offset.y / drag.bounds.size.height;
        let before = self.picker.color;
        self.picker.color.update(drag.part, x, y);
        let value = self.picker.value();
        let hex = accent::hex(value);
        if value != accent::base()
            || self.accent_error.is_some()
            || self.accent_input.read(cx).value().as_ref() != hex.as_str()
        {
            accent::set_base(value);
            self.accent_error = None;
            self.accent_input
                .update(cx, |field, cx| field.set_value(hex, w, cx));
        } else if before == self.picker.color {
            return;
        }
        cx.notify();
    }

    pub(super) fn cancel_pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.picker.drag.take() else {
            return;
        };
        self.picker.color = drag.initial;
        accent::set_base(self.prefs.accent_base());
        self.accent_input.update(cx, |field, cx| {
            field.set_value(self.prefs.accent_color.clone(), w, cx)
        });
        cx.notify();
    }

    pub(super) fn finish_pick(
        &mut self,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.picker.active() {
            return;
        }
        self.preview_pick(position, w, cx);
        self.picker.drag = None;
        let hex = accent::hex(self.picker.value());
        if self.prefs.accent_color != hex {
            self.prefs.accent_color = hex;
            self.commit_accent(cx);
        }
        cx.notify();
    }

    fn picker_area(&self, part: Part, area: Div, cx: &mut Context<Self>) -> Div {
        let bounds = Rc::new(BoundsCell::new(Bounds::<Pixels>::default()));
        let measured = bounds.clone();
        area.relative()
            .cursor_pointer()
            .child(
                canvas(move |b, _, _| measured.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |a, e: &MouseDownEvent, w, cx| {
                    let bounds = bounds.get();
                    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                        return;
                    }
                    if let Part::Wheel = part {
                        let delta = e.position - bounds.center();
                        if (delta.x / bounds.size.width).hypot(delta.y / bounds.size.height) > 0.5 {
                            return;
                        }
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                    w.focus(&a.focus, cx);
                    a.picker.drag = Some(Drag {
                        part,
                        bounds,
                        initial: a.picker.color,
                    });
                    a.preview_pick(e.position, w, cx);
                }),
            )
    }

    pub(super) fn color_picker(&self, p: shell::Palette, cx: &mut Context<Self>) -> Div {
        let color = self.picker.color;
        let handle = |x: f32, y: f32| {
            div()
                .absolute()
                .left(relative(x))
                .top(relative(y))
                .ml(px(-8.))
                .mt(px(-8.))
                .size(px(16.))
                .rounded_full()
                .bg(rgb(color.rgb()))
                .border_2()
                .border_color(rgb(0xffffff))
                .shadow_sm()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .border_1()
                        .border_color(rgba(0x00000055)),
                )
        };
        let (x, y) = color.marker();
        let field = div()
            .size(px(DIAMETER as f32))
            .flex_none()
            .child(img(wheel_image()).size_full())
            .child(handle(x, y));
        let brightest = Hsv { v: 1., ..color }.rgb();
        let slider = div()
            .flex_1()
            .h(px(14.))
            .rounded_full()
            .bg(linear_gradient(
                90.,
                linear_color_stop(rgb(0), 0.),
                linear_color_stop(rgb(brightest), 1.),
            ))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .border_1()
                    .border_color(rgba(0x00000026)),
            )
            .child(handle(color.v, 0.5));
        shell::column()
            .gap(px(14.))
            .items_center()
            .w(px(312.))
            .max_w_full()
            .flex_none()
            .py(px(6.))
            .px(px(8.))
            .child(self.picker_area(Part::Wheel, field, cx))
            .child(
                shell::row()
                    .w_full()
                    .gap(px(14.))
                    .child(shell::text("亮度", 12.5, p.muted))
                    .child(self.picker_area(Part::Brightness, slider, cx))
                    .child(
                        shell::text(format!("{:.0}%", color.v * 100.), 12., p.muted)
                            .w(px(42.))
                            .text_right(),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Hsv, Part};
    #[test]
    fn hex_colors_roundtrip_and_greys_keep_the_hue() {
        for color in (0..=0xffffff)
            .step_by(997)
            .chain([0xffffff, 0, 0x808080, 0x4f8ef7])
        {
            assert_eq!(Hsv::from_rgb(color, 0.32).rgb(), color);
        }
        assert_eq!(Hsv::from_rgb(0x888888, 0.37).h, 0.37);
    }
    #[test]
    fn wheel_preserves_hue_in_center_and_clamps_outside_drag_to_rim() {
        let mut c = Hsv::default();
        c.update(Part::Wheel, -0.5, 0.5);
        assert_eq!(c.rgb(), 0x00ffff);
        assert_eq!(c.s, 1.);
        c.update(Part::Wheel, 0.5, 0.5);
        assert_eq!(c.rgb(), 0xffffff);
        assert_eq!(c.h, 0.5);
        c.update(Part::Brightness, -0.2, 0.);
        assert_eq!(c.rgb(), 0);
        c.update(Part::Wheel, 1., 0.5);
        assert_eq!(c.rgb(), 0xff0000);
        c.update(Part::Brightness, 0.5, 0.);
        assert_eq!(c.rgb(), 0x800000);
        c.update(Part::Brightness, 2., 0.);
        assert_eq!(c.rgb(), 0xff0000);
    }

    #[test]
    fn marker_maps_back_to_selected_color_in_all_quadrants() {
        for rgb in [
            0x00ff00, 0x4f8ef7, 0xaabbcc, 0xff9834, 0xcc00ff, 0x008080, 0x323232,
        ] {
            let mut c = Hsv::from_rgb(rgb, 0.);
            let (x, y) = c.marker();
            c.update(Part::Wheel, x, y);
            assert_eq!(c.rgb(), rgb);
        }
    }
}
