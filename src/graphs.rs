//! GPUI chart primitives. Plot x coordinates use sample timestamps, not frame counts.
use crate::{
    accent,
    model::{font_px, fraction, size as bytes},
    snapshot::{Snapshot, metrics},
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(Clone, Copy)]
struct Colors {
    surface: Rgba,
    border: Rgba,
    ink: Rgba,
    muted: Rgba,
    series: [Rgba; 5],
}

impl Colors {
    fn new(dark: bool) -> Self {
        let tone = |night, day| rgb(if dark { night } else { day });
        Self {
            surface: tone(0x282828, 0xffffff),
            border: tone(0x3d3d3d, 0xe5e5e5),
            ink: tone(0xf5f5f5, 0x191919),
            muted: tone(0xb4b4b4, 0x606060),
            series: [
                rgb(accent::accent(dark)),
                tone(0xb3a1fa, 0x7652c2),
                tone(0xffbd69, 0xba6705),
                tone(0x69d6bc, 0x00846e),
                tone(0xf69dc2, 0xc13875),
            ],
        }
    }

    fn panel(self) -> Div {
        div()
            .flex()
            .min_w_0()
            .min_h_0()
            .rounded(px(8.))
            .bg(self.surface)
            .border_1()
            .border_color(self.border)
            .text_color(self.ink)
            .overflow_hidden()
    }
}

fn label(txt: impl Into<SharedString>, color: Rgba, font_size: f32) -> Div {
    div()
        .text_size(font_px(font_size))
        .line_height(font_px(font_size + 5.))
        .text_color(color)
        .whitespace_nowrap()
        .child(txt.into())
}

fn dot(color: Rgba) -> Div {
    div().size(px(8.)).flex_none().rounded_full().bg(color)
}

fn row() -> Div {
    div().flex().items_center().min_w_0().justify_between()
}

fn track(ratio: f32, color: Rgba, colors: Colors) -> Div {
    div()
        .flex()
        .w_full()
        .h(px(5.))
        .rounded_full()
        .overflow_hidden()
        .bg(colors.muted.opacity(0.13))
        .child(div().h_full().w(relative(ratio)).bg(color).rounded_full())
}

/// Points are normalized from left to right and from the bottom to the top.
pub(super) fn plot(
    segments: Vec<Vec<(f32, f32)>>,
    color: Rgba,
    grid: Option<Rgba>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            if b.size.width < px(10.) || b.size.height < px(8.) {
                return;
            }
            let height = b.size.height - px(6.);
            let width = b.size.width - px(6.);
            let base = b.bottom() - px(3.);
            let left = b.left() + px(3.);
            if let Some(grid) = grid {
                for i in 0..=4 {
                    let t = i as f32 / 4.;
                    window.paint_quad(fill(
                        Bounds::new(point(left, base - height * t), size(width, px(1.))),
                        grid,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(left + width * t, base - height), size(px(1.), height)),
                        grid,
                    ));
                }
            }
            for samples in segments {
                let mut path = PathBuilder::stroke(px(if grid.is_some() { 2. } else { 1.6 }));
                let mut area = PathBuilder::fill();
                let mut last = None;
                for (x, y) in samples {
                    let p = point(left + width * x, base - height * y);
                    if last.is_none() {
                        area.move_to(point(p.x, base));
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                    area.line_to(p);
                    last = Some(p);
                }
                let Some(end) = last else { continue };
                area.line_to(point(end.x, base));
                area.close();
                if let Ok(area) = area.build() {
                    window.paint_path(
                        area,
                        linear_gradient(
                            180.,
                            linear_color_stop(color.opacity(0.26), 0.),
                            linear_color_stop(color.opacity(0.02), 1.),
                        ),
                    );
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
                let marker = Bounds::new(end - point(px(2.7), px(2.7)), size(px(5.4), px(5.4)));
                window.paint_quad(fill(marker, color).corner_radii(px(3.)));
            }
        },
    )
    .size_full()
}

fn age_position(now: u64, time: u64, span: u64) -> f32 {
    1. - fraction(now.saturating_sub(time), span)
}

#[cfg(test)]
fn spark_points(s: &Snapshot, metric: usize) -> Vec<Vec<(f32, f32)>> {
    rolling_points(s, metric, 1.)
}

fn blend(from: f32, to: f32, progress: f32) -> f32 {
    if progress >= 1. {
        to
    } else {
        from + (to - from) * progress
    }
}

fn rolling_points(s: &Snapshot, metric: usize, progress: f32) -> Vec<Vec<(f32, f32)>> {
    let Some(&(first, _)) = s.trends.first() else {
        return vec![];
    };
    let now = s.system.timestamp_ms;
    let span = now.saturating_sub(first).clamp(4_000, 60_000);
    let prev = s.trends.iter().rev().nth(1);
    let prev_time = prev.map_or(now, |v| v.0);
    let prev_span = prev_time.saturating_sub(first).clamp(4_000, 60_000);
    let missing = |t| metric == 3 && s.standby_gaps.binary_search(&t).is_ok();
    let bounds = |until: u64| {
        let (lo, hi) = s
            .trends
            .iter()
            .filter(|(t, _)| *t <= until && !missing(*t))
            .fold((u64::MAX, 0), |(lo, hi), (_, v)| {
                (lo.min(v[metric]), hi.max(v[metric]))
            });
        if lo > hi {
            return None;
        }
        let pad = ((hi - lo) / 6).max(16 * 1024 * 1024);
        let floor = lo.saturating_sub(pad);
        Some((floor, hi.saturating_add(pad) - floor))
    };
    let Some((floor, range)) = bounds(now) else {
        return vec![];
    };
    let old_bounds = if progress < 1. {
        bounds(prev_time)
    } else {
        None
    };
    let mut segments = Vec::new();
    let mut line = Vec::new();
    for &(t, v) in &s.trends {
        if missing(t) {
            if !line.is_empty() {
                segments.push(std::mem::take(&mut line));
            }
        } else {
            let x = blend(
                age_position(prev_time, t, prev_span),
                age_position(now, t, span),
                progress,
            );
            let y = fraction(v[metric].saturating_sub(floor), range);
            let y = if let Some((base, height)) = old_bounds
                && (t < now || !missing(prev_time))
            {
                let old = if t == now {
                    prev.map_or(v[metric], |(_, v)| v[metric])
                } else {
                    v[metric]
                };
                blend(fraction(old.saturating_sub(base), height), y, progress)
            } else {
                y
            };
            line.push((x, y));
        }
    }
    if !line.is_empty() {
        segments.push(line);
    }
    segments
}

pub fn mini(s: &Snapshot, dark: bool, progress: f32) -> Div {
    let c = Colors::new(dark);
    div().w_full().flex_1().min_h_0().child(plot(
        rolling_points(s, 0, progress),
        c.series[0],
        Some(c.border),
    ))
}

/// Five independent, auto-scaled, one-minute charts. All series have the same time axis.
pub fn ribbon(s: &Snapshot, dark: bool, progress: f32) -> Div {
    let colors = Colors::new(dark);
    let values = metrics(&s.system);
    let mut strip = colors.panel().w_full().h(px(122.)).flex_none();
    for (i, title) in ["物理内存", "系统提交", "系统缓存", "备用内存", "内核池"]
        .into_iter()
        .enumerate()
    {
        let c = colors.series[i];
        let limit = if i == 1 {
            s.system.commit_limit
        } else {
            s.system.total
        };
        let available = limit > 0 && (i != 3 || s.system.lists.is_some());
        let mut cell = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(10.))
            .pb(px(6.))
            .px(px(12.))
            .overflow_hidden();
        if i != 0 {
            cell = cell.border_l_1().border_color(colors.border);
        }
        let amount = if available {
            bytes(values[i])
        } else {
            "—".to_owned()
        };
        let (number, unit) = amount.split_once(' ').unwrap_or((&amount, ""));
        let percent = if available {
            format!("{:.1}%", fraction(values[i], limit) * 100.)
        } else {
            String::new()
        };
        let previous = s
            .trends
            .iter()
            .rev()
            .nth(1)
            .filter(|(time, _)| i != 3 || s.standby_gaps.binary_search(time).is_err());
        let mut digits = div().relative().h(px(32.)).overflow_hidden().child(label(
            number.to_owned(),
            colors.ink,
            26.,
        ));
        if available
            && progress < 1.
            && let Some((_, v)) = previous
        {
            let past = bytes(v[i]);
            if past != amount
                && let Some((n, u)) = past.split_once(' ')
                && u == unit
            {
                let direction = if values[i] > v[i] { 1. } else { -1. };
                let dy = direction * 32.;
                digits = div()
                    .relative()
                    .h(px(32.))
                    .overflow_hidden()
                    .child(
                        label(number.to_owned(), colors.ink, 26.)
                            .relative()
                            .top(px(dy * (1. - progress))),
                    )
                    .child(
                        label(n.to_owned(), colors.ink, 26.)
                            .absolute()
                            .left_0()
                            .top(px(-dy * progress)),
                    );
            }
        }
        let mut cell = cell
            .child(
                row()
                    .h(px(20.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(dot(c))
                            .child(label(title, colors.muted, 13.)),
                    )
                    .child(label(percent, colors.muted, 12.)),
            )
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .h(px(39.))
                    .gap(px(5.))
                    .child(digits)
                    .child(label(unit.to_owned(), colors.muted, 13.)),
            );
        if available {
            cell = cell.child(div().w_full().flex_1().min_h_0().child(plot(
                rolling_points(s, i, progress),
                c,
                None,
            )));
        } else {
            cell = cell.child(label("数据不可用", colors.muted, 12.));
        }
        strip = strip.child(cell);
    }
    strip
}

/// Percentages use integer grid steps, leaving at least one percent of headroom
/// around the observed series except at the physical boundaries (0 and 100%).
fn percent_axis(s: &Snapshot) -> (u32, u32) {
    let now = fraction(
        s.system.total.saturating_sub(s.system.available),
        s.system.total,
    ) * 100.;
    let (lo, hi) = s.history.iter().fold((now, now), |(lo, hi), (_, v)| {
        let y = fraction(*v, s.system.total) * 100.;
        (lo.min(y), hi.max(y))
    });
    let floor = (lo.floor() as u32).saturating_sub(1);
    let ceil = (hi.ceil() as u32 + 1).min(100);
    let step = (ceil - floor).div_ceil(4).max(1);
    (floor.min(100 - step * 4), step)
}

/// Grow the horizontal range in labelled steps as real history arrives.
fn history_span(s: &Snapshot) -> u64 {
    let elapsed = s
        .history
        .first()
        .map_or(0, |(t, _)| s.system.timestamp_ms.saturating_sub(*t));
    span_for(elapsed)
}

fn span_for(elapsed: u64) -> u64 {
    [8_000, 20_000, 40_000, 60_000, 90_000]
        .into_iter()
        .find(|span| *span >= elapsed)
        .unwrap_or(120_000)
}

fn history_panel(
    s: &Snapshot,
    c: Colors,
    progress: f32,
    recent: Option<&crate::compare::Recent>,
    cx: &mut Context<crate::Atlas>,
) -> Div {
    let sys = &s.system;
    let (lo, step) = percent_axis(s);
    let span = history_span(s);
    let prev = s.history.iter().rev().nth(1).copied();
    let old_time = prev.map_or(sys.timestamp_ms, |p| p.0);
    let old_span = span_for(old_time.saturating_sub(s.history.first().map_or(old_time, |p| p.0)));
    let pts: Vec<_> = s
        .history
        .iter()
        .map(|(t, v)| {
            let percent = fraction(*v, sys.total) * 100.;
            (
                blend(
                    age_position(old_time, *t, old_span),
                    age_position(sys.timestamp_ms, *t, span),
                    progress,
                ),
                {
                    let old = if *t == sys.timestamp_ms {
                        prev.map_or(percent, |(_, v)| fraction(v, sys.total) * 100.)
                    } else {
                        percent
                    };
                    ((blend(old, percent, progress) - lo as f32) / (4 * step) as f32).clamp(0., 1.)
                },
            )
        })
        .collect();
    // Give each timestamp the area up to the midpoint of its neighbours.
    // Events bind to real sample times even when sampling intervals change.
    let mut overlay = div().absolute().inset_0().mx(px(3.)).my(px(5.));
    for (i, &(time, amount)) in s.history.iter().enumerate() {
        let x = pts[i].0;
        let start = if i == 0 {
            (x - 0.018).max(0.)
        } else {
            (pts[i - 1].0 + x) * 0.5
        };
        let end = pts.get(i + 1).map_or(1., |p| (x + p.0) * 0.5);
        let ready = recent.is_some_and(|r| r.find(time).is_some());
        let action = if ready {
            "  ·  单击对比进程"
        } else {
            ""
        };
        let tip = format!(
            "{}  ·  {}{}",
            crate::snapshot::local_time(time, false),
            bytes(amount),
            action
        );
        overlay = overlay.child(
            div()
                .id(("history-point", i))
                .absolute()
                .left(relative(start))
                .w(relative((end - start).max(0.)))
                .h_full()
                .hover(move |v| v.bg(c.series[0].opacity(0.10)))
                .tooltip(move |w, cx| crate::Tooltip::new(tip.clone()).build(w, cx))
                .when(ready, |v| {
                    v.cursor_pointer().on_click(cx.listener(move |a, _, w, cx| {
                        a.compare_at(time, w, cx);
                    }))
                }),
        );
    }
    let used = sys.total.saturating_sub(sys.available);
    let mut axis = div()
        .flex()
        .flex_col()
        .justify_between()
        .w(px(38.))
        .text_right()
        .mr(px(10.));
    let mut times = row().pl(px(50.));
    for i in 0..=4 {
        axis = axis.child(label(format!("{}%", lo + (4 - i) * step), c.muted, 11.));
        let time = if i == 4 {
            "当前".to_string()
        } else {
            format!("{} 秒前", (4 - i) as f32 * span as f32 / 4_000.)
        };
        times = times.child(label(time, c.muted, 11.5));
    }
    let title = row()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(12.))
                .child(label("已用物理内存", c.ink, 16.).font_weight(FontWeight::SEMIBOLD))
                .child(label(
                    format!("{:.1}%", fraction(used, sys.total) * 100.),
                    c.series[0],
                    22.,
                ))
                .child(label(
                    format!("{}  /  {}", bytes(used), bytes(sys.total)),
                    c.muted,
                    13.,
                )),
        )
        .when(recent.is_some(), |v| {
            v.child(label("单击采样点对比进程", c.muted, 12.))
        })
        .child(label(
            format!("可用  {}", bytes(sys.available)),
            c.muted,
            14.,
        ));
    c.panel()
        .w_full()
        .flex_col()
        .flex_1()
        .min_h(px(192.))
        .px(px(18.))
        .py(px(13.))
        .gap(px(5.))
        .child(title)
        .child(
            div().flex().min_h_0().flex_1().child(axis).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(5.))
                    .relative()
                    .child(plot(vec![pts], c.series[0], Some(c.border)))
                    .child(overlay),
            ),
        )
        .child(times)
}

fn group(title: &'static str, c: Colors) -> Div {
    c.panel()
        .flex_col()
        .flex_1()
        .px(px(16.))
        .py(px(15.))
        .gap(px(12.))
        .child(label(title, c.ink, 15.).font_weight(FontWeight::SEMIBOLD))
}

fn summary_panel(s: &Snapshot, c: Colors) -> Div {
    let sys = &s.system;
    let used = sys.total.saturating_sub(sys.available);
    let list = if let Some(l) = &sys.lists {
        let dirty = l.modified.saturating_add(l.modified_no_write);
        vec![
            ("活动及其他", used.saturating_sub(dirty), c.series[0]),
            ("已修改", dirty, c.series[2]),
            ("备用", l.standby_total(), c.series[3]),
            ("已清零", l.zeroed, c.series[1]),
            ("空闲", l.free, c.series[4]),
        ]
    } else {
        vec![
            ("已用", used, c.series[0]),
            ("可用", sys.available, c.series[3]),
        ]
    };
    let mut bar = div()
        .flex()
        .w_full()
        .h(px(9.))
        .rounded_full()
        .overflow_hidden();
    let mut entries = div().flex().flex_col().justify_between().flex_1().min_h_0();
    for (k, v, color) in list {
        bar = bar.child(div().h_full().w(relative(fraction(v, sys.total))).bg(color));
        entries = entries.child(
            row()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(dot(color))
                        .child(label(k, c.muted, 13.)),
                )
                .child(label(bytes(v), c.ink, 13.5)),
        );
    }
    group("物理内存分布", c).child(bar).child(entries)
}

fn kernel_panel(s: &Snapshot, c: Colors) -> Div {
    let sys = &s.system;
    let mut entries = div().flex().flex_col().justify_between().min_h_0().flex_1();
    for (k, n) in [
        ("已提交", sys.commit),
        ("提交上限", sys.commit_limit),
        ("提交峰值", sys.commit_peak),
        ("分页池", sys.paged_pool),
        ("非分页池", sys.nonpaged_pool),
        ("系统缓存", sys.cache),
    ] {
        entries = entries.child(row().child(label(k, c.muted, 13.)).child(label(
            bytes(n),
            c.ink,
            13.5,
        )));
    }
    group("提交与内核", c).child(entries)
}

fn process_panel(s: &Snapshot, c: Colors) -> Div {
    let mut entries = div().flex().flex_col().min_h_0().flex_1().justify_between();
    let mut sorted = s.system.processes.iter().collect::<Vec<_>>();
    sorted.sort_unstable_by_key(|p| (std::cmp::Reverse(p.working_set), p.pid));
    let max = sorted.first().map_or(0, |p| p.working_set);
    if sorted.is_empty() {
        entries = entries.child(label("进程数据不可用", c.muted, 13.));
    }
    for p in sorted.into_iter().take(5) {
        entries = entries.child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .min_w_0()
                                .gap(px(7.))
                                .child(label(p.name.clone(), c.ink, 13.).min_w_0().truncate())
                                .child(label(p.pid.to_string(), c.muted, 11.5).flex_none()),
                        )
                        .child(label(bytes(p.working_set), c.muted, 13.).flex_none()),
                )
                .child(track(fraction(p.working_set, max), c.series[0], c)),
        );
    }
    group("工作集排行", c).flex_grow(1.34).child(entries)
}

pub fn overview(
    s: &Snapshot,
    dark: bool,
    progress: f32,
    recent: Option<&crate::compare::Recent>,
    cx: &mut Context<crate::Atlas>,
) -> Div {
    let c = Colors::new(dark);
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h(px(480.))
        .min_w_0()
        .gap(px(12.))
        .child(history_panel(s, c, progress, recent, cx))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .flex_1()
                .min_h(px(236.))
                .gap(px(12.))
                .child(summary_panel(s, c))
                .child(kernel_panel(s, c))
                .child(process_panel(s, c)),
        )
}

#[cfg(test)]
mod tests {
    use super::{Snapshot, age_position, history_span, percent_axis, spark_points};
    use crate::core::Sample;

    #[test]
    fn rolling_chart_interpolates_timestamps_and_rescaling_without_altering_samples() {
        let mut s = Snapshot::default();
        for i in 0..=3 {
            s.update(Sample {
                timestamp_ms: 1000 * i,
                total: 1 << 30,
                available: (1024 - i * 16) << 20,
                ..Default::default()
            });
        }
        let before = super::rolling_points(&s, 0, 1.);
        s.update(Sample {
            timestamp_ms: 4000,
            total: 1 << 30,
            available: 0,
            ..Default::default()
        });
        let start = super::rolling_points(&s, 0, 0.);
        let mid = super::rolling_points(&s, 0, 0.5);
        let end = super::rolling_points(&s, 0, 1.);
        assert_eq!(&start[0][..4], &before[0]);
        assert!(start[0][2].0 > mid[0][2].0 && mid[0][2].0 > end[0][2].0);
        assert_eq!(end[0][4].0, 1.);
        assert_eq!(s.trends[4].1[0], 1 << 30);
    }

    #[test]
    fn missing_standby_breaks_only_its_own_series_and_survives_roundtrip() {
        let mut s = Snapshot::default();
        for t in 1..=4 {
            s.update(Sample {
                timestamp_ms: t,
                total: 8192,
                page_size: 4096,
                lists: (t != 2).then(Default::default),
                ..Default::default()
            });
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gaps.ratlas");
        s.save(&file).unwrap();
        let saved = Snapshot::open(&file).unwrap();
        let segments = spark_points(&saved, 3);
        assert_eq!(segments.iter().map(Vec::len).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(spark_points(&saved, 0)[0].len(), 4);
        s.update(Sample {
            timestamp_ms: 90_000,
            lists: Some(Default::default()),
            ..Default::default()
        });
        assert!(s.standby_gaps.is_empty());
    }

    #[test]
    fn axes_respect_sample_age_and_physical_limits() {
        let mut s = Snapshot::default();
        for (time, available) in [(1_000, 100), (2_000, 50), (3_000, 0)] {
            s.update(Sample {
                timestamp_ms: time,
                total: 100,
                available,
                ..Default::default()
            });
        }
        assert_eq!(percent_axis(&s), (0, 25));
        assert_eq!(history_span(&s), 8_000);
        assert_eq!(age_position(3_000, 1_000, history_span(&s)), 0.75);
        s.update(Sample {
            timestamp_ms: 121_000,
            total: 100,
            available: 0,
            ..Default::default()
        });
        assert_eq!(history_span(&s), 120_000);
        let points = spark_points(&s, 0);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0][0].0, 1.);
        assert!((0. ..=1.).contains(&points[0][0].1));
    }
}
