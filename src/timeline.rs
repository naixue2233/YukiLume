use super::*;
use crate::shell::{bold, colors, column, row, spacer, text};
use studio::Edit;
const SPANS: [u64; 5] = [120, 300, 900, 3600, 86400];
#[derive(Default)]
pub struct State {
    pub range: usize,
    pub track: Option<String>,
    pub hover: Option<u64>,
    pub anchor: Option<u64>,
    pub end: Option<u64>,
    pub dragging: bool,
    pub play: Option<Instant>,
}
impl State {
    pub fn clear(&mut self) {
        self.hover = None;
        self.anchor = None;
        self.end = None;
        self.dragging = false;
        self.play = None;
    }
}
impl Atlas {
    fn slice(&self) -> Vec<&Arc<core::Sample>> {
        let span = SPANS[self.studio.time.range] * 1000;
        let t = self
            .monitor
            .archive
            .back()
            .map_or(0, |s| s.timestamp_ms.saturating_sub(span));
        let split = self
            .recent
            .samples()
            .next()
            .map_or(u64::MAX, |s| s.timestamp_ms);
        self.monitor
            .archive
            .iter()
            .take_while(|s| s.timestamp_ms < split)
            .chain(self.recent.samples())
            .filter(|s| s.timestamp_ms >= t)
            .collect()
    }
    pub fn time_edit(&mut self, edit: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let samples = self.slice();
        let times = samples.iter().map(|s| s.timestamp_ms).collect::<Vec<_>>();
        let st = &mut self.studio.time;
        match edit {
            Edit::Range(i) => {
                st.clear();
                st.range = i.min(4);
            }
            Edit::Track(i) => {
                st.track = self.prefs.studio.watches.keys().nth(i).cloned();
                st.clear();
            }
            Edit::TrackAll => {
                st.track = None;
                st.clear();
            }
            Edit::Play => {
                st.hover = None;
                st.anchor = None;
                if st.play.is_some() {
                    st.play = None;
                } else {
                    st.play = Some(Instant::now());
                    if st.end == times.last().copied() || st.end.is_none() {
                        st.end = times.first().copied();
                    }
                }
            }
            Edit::Next(step) => {
                st.hover = None;
                if times.is_empty() {
                    return;
                }
                let t = st.end.unwrap_or(times[0]);
                let i = if step > 0 {
                    times.partition_point(|v| *v <= t)
                } else {
                    times.partition_point(|v| *v < t).saturating_sub(1)
                };
                st.end = times.get(i).copied().or_else(|| times.last().copied());
                if i + 1 >= times.len() {
                    st.play = None;
                }
            }
            Edit::Compare => {
                let Some(x) = st.anchor.or_else(|| times.first().copied()) else {
                    return;
                };
                let Some(y) = st.end.or_else(|| times.last().copied()) else {
                    return;
                };
                if x == y {
                    self.note("请拖选两个不同的时间点");
                    return;
                }
                let sample = |t| {
                    self.recent.find(t).or_else(|| {
                        self.monitor
                            .archive
                            .iter()
                            .find(|s| s.timestamp_ms == t)
                            .cloned()
                    })
                };
                let (Some(first), Some(last)) = (sample(x.min(y)), sample(x.max(y))) else {
                    self.note("选中样本已过期，请重新拖选");
                    return;
                };
                if first.processes.is_empty() || last.processes.is_empty() {
                    self.note("选中时刻缺少进程列表");
                    return;
                }
                self.studio.history = false;
                st.clear();
                let snap = Snapshot {
                    system: last,
                    boot_id: self.snap.boot_id,
                    ..Default::default()
                };
                self.finish(Output::opened(snap, first), w, cx);
                self.sort = compare::Filter::Growing.sort();
                self.reorder();
                self.note("正在回看选定区间，定时清理已关闭。点击「返回实时」继续采样。");
            }
            _ => {}
        }
        cx.notify();
    }
    pub fn timeline(&self, cx: &mut Context<Self>) -> Div {
        let st = &self.studio.time;
        let p = colors(self.dark);
        let mut controls = row().w_full().flex_wrap().gap(px(5.));
        for (i, n) in ["2 分钟", "5 分钟", "15 分钟", "1 小时", "24 小时"]
            .into_iter()
            .enumerate()
        {
            controls = controls.child(self.setting_chip(
                p,
                "span",
                i,
                n,
                st.range == i,
                Cmd::Studio(Edit::Range(i)),
                cx,
            ));
        }
        controls = controls.child(spacer()).child(self.btn(
            "back-time",
            Cmd::Studio(Edit::History),
            "",
            "返回",
            "",
            cx,
        ));
        let mut card = column()
            .w_full()
            .gap(px(12.))
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .rounded(px(self.prefs.studio.radius as f32))
            .p(px(16.))
            .child(controls);
        let mut tracks = row()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .child(self.setting_chip(
                p,
                "curve",
                0,
                "物理内存",
                st.track.is_none(),
                Cmd::Studio(Edit::TrackAll),
                cx,
            ));
        for (i, n) in self.prefs.studio.watches.keys().enumerate() {
            let active = st.track.as_ref() == Some(n);
            tracks = tracks.child(
                row()
                    .id(("watch-chart", i))
                    .cursor_pointer()
                    .bg(if active { p.selected } else { p.body })
                    .rounded(px(6.))
                    .px(px(9.))
                    .h(px(30.))
                    .max_w(px(220.))
                    .child(text(n.clone(), 13., if active { p.accent } else { p.ink }).truncate())
                    .on_click(cx.listener(move |a, _, w, cx| a.time_edit(Edit::Track(i), w, cx))),
            );
        }
        card = card.child(tracks);
        let samples = self.slice();
        if samples.len() < 2 {
            return card.child(text("正在记录，等待下一次采样…", 14., p.muted));
        }
        let values = samples
            .iter()
            .map(|s| {
                let v = if let Some(name) = &st.track {
                    s.processes
                        .iter()
                        .filter(|p| p.name.to_lowercase() == *name)
                        .fold(0u64, |sum, p| sum.saturating_add(p.working_set))
                } else {
                    s.total.saturating_sub(s.available)
                };
                (s.timestamp_ms, v)
            })
            .collect::<Vec<_>>();
        let start = values[0].0;
        let last = values.last().unwrap().0;
        let lo = values.iter().map(|x| x.1).min().unwrap();
        let hi = values.iter().map(|x| x.1).max().unwrap();
        let x = |v: u64| model::fraction(v.saturating_sub(start), last - start);
        let y = |v: u64| 0.06 + 0.88 * model::fraction(v - lo, (hi - lo).max(1));
        let pts = values.iter().map(|(t, v)| (x(*t), y(*v))).collect();
        let focus = if st.play.is_some() {
            st.end
        } else {
            st.hover.or(st.end)
        }
        .unwrap_or(last);
        let i = values
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| v.0.abs_diff(focus))
            .unwrap()
            .0;
        let (at, used) = values[i];
        let mut graph = div()
            .w_full()
            .h(px(202.))
            .flex_none()
            .relative()
            .overflow_hidden()
            .child(graphs::plot(vec![pts], p.accent, Some(p.border)));
        if let (Some(a), Some(b)) = (st.anchor, st.end) {
            graph = graph.child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(relative(x(a.min(b))))
                    .w(relative((x(a) - x(b)).abs()))
                    .bg(p.accent.opacity(0.12)),
            );
        }
        graph = graph
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(x(at)))
                    .w(px(1.))
                    .h_full()
                    .bg(p.accent),
            )
            .child(
                div()
                    .absolute()
                    .top(relative(1. - y(used)))
                    .w_full()
                    .h(px(1.))
                    .bg(p.accent.opacity(0.45)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(7.))
                    .left(relative((x(at) - 0.10).clamp(0., 0.65)))
                    .p(px(7.))
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(6.))
                    .child(bold(
                        format!("{}   {}", local_time(at, false), bytes(used)),
                        13.,
                        p.accent,
                    )),
            );
        let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let draw = bounds.clone();
        let nearest = std::rc::Rc::new(move |pos: Point<Pixels>| {
            let b = bounds.get();
            let f = ((pos.x - b.left()) / b.size.width.max(px(1.))).clamp(0., 1.);
            let t = start + ((last - start) as f64 * f as f64) as u64;
            values.iter().min_by_key(|v| v.0.abs_diff(t)).unwrap().0
        });
        let down = nearest.clone();
        graph = graph
            .child(
                canvas(move |b, _, _| draw.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |a, e: &MouseDownEvent, _, cx| {
                    let st = &mut a.studio.time;
                    st.play = None;
                    st.dragging = true;
                    st.anchor = Some(down(e.position));
                    st.end = st.anchor;
                    st.hover = st.end;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |a, e: &MouseMoveEvent, _, cx| {
                let st = &mut a.studio.time;
                let t = Some(nearest(e.position));
                st.hover = t;
                if st.dragging && e.pressed_button == Some(MouseButton::Left) {
                    st.end = t;
                } else {
                    st.dragging = false;
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|a, _, _, cx| {
                    a.studio.time.dragging = false;
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|a, e: &ScrollEvent, w, cx| {
                let i = a.studio.time.range;
                let d = e.delta.pixel_delta(px(16.)).y;
                if d != px(0.) {
                    a.time_edit(
                        Edit::Range(if d > px(0.) {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(4)
                        }),
                        w,
                        cx,
                    );
                }
                cx.stop_propagation();
            }));
        let mut player = row().w_full().flex_wrap().gap(px(6.));
        for (id, label, cmd) in [
            ("t-prev", "上一点", Edit::Next(-1)),
            (
                "t-play",
                if st.play.is_some() {
                    "暂停"
                } else {
                    "回放"
                },
                Edit::Play,
            ),
            ("t-next", "下一点", Edit::Next(1)),
            ("t-diff", "对比区间进程", Edit::Compare),
        ] {
            player = player.child(self.btn(id, Cmd::Studio(cmd), "", label, "", cx));
        }
        player = player.child(spacer()).child(text(
            format!(
                "{}  →  {}",
                local_time(st.anchor.unwrap_or(start), false),
                local_time(st.end.unwrap_or(last), false)
            ),
            13.,
            p.accent,
        ));
        card = card
            .child(
                row()
                    .justify_between()
                    .child(bold(
                        if st.track.is_some() {
                            "同名工作集合计"
                        } else {
                            "已用物理内存"
                        },
                        15.,
                        p.ink,
                    ))
                    .child(text(
                        format!(
                            "最低 {}    最高 {}    ·    滚轮缩放，拖选区间",
                            bytes(lo),
                            bytes(hi)
                        ),
                        12.,
                        p.muted,
                    )),
            )
            .child(graph)
            .child(
                row()
                    .justify_between()
                    .child(text(local_time(start, true), 12., p.muted))
                    .child(text(local_time(last, true), 12., p.muted)),
            )
            .child(player)
            .child(text("对比区间将暂停实时采样并关闭定时清理。", 12., p.muted));
        let mut top = samples[i].processes.iter().collect::<Vec<_>>();
        top.sort_unstable_by_key(|p| std::cmp::Reverse(p.working_set));
        card = card.child(bold(
            format!("{}  ·  工作集前三", local_time(at, false)),
            14.,
            p.ink,
        ));
        for proc in top.into_iter().take(3) {
            card = card.child(
                row()
                    .child(
                        text(format!("{}   ·   PID {}", proc.name, proc.pid), 13., p.ink)
                            .truncate(),
                    )
                    .child(spacer())
                    .child(bold(bytes(proc.working_set), 13., p.ink)),
            );
        }
        card = card.child(bold("最近 10 分钟  ·  私有提交持续增长", 14., p.ink));
        if self.monitor.rising.is_empty() {
            card = card.child(text(
                "暂无符合条件的进程。满 10 分钟后评估，持续增长仅供排查。",
                12.,
                p.muted,
            ));
        }
        for ((pid, _), n, v) in &self.monitor.rising {
            card = card.child(
                row()
                    .child(text(format!("{n}  ·  PID {pid}"), 13., p.ink))
                    .child(spacer())
                    .child(bold(format!("+{}", bytes(*v)), 13., p.accent)),
            );
        }
        card
    }
}
impl Output {
    fn opened(snap: Snapshot, base: Arc<core::Sample>) -> TaskResult {
        Ok(Output::Opened(snap, "历史回放.ratlas".into(), Some(base)))
    }
}
