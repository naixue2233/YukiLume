//! Presentation-only grouping. The original order stays available for exports.
use super::*;
use crate::shell::{bold, colors, column, row, spacer, text};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Header(usize),
    Row(usize, bool),
}

#[derive(Default)]
pub struct Groups {
    pub visible: Option<Vec<Item>>,
    pub headers: Vec<Group>,
    pub open: HashSet<String>,
}
pub struct Group {
    pub key: String,
    pub ids: Vec<usize>,
    pub cells: Vec<Cell>,
}

impl Groups {
    pub fn toggle(&mut self, key: &str) {
        if !self.open.remove(key) {
            self.open.insert(key.into());
        }
    }
    pub fn refresh(&mut self, data: &Table, order: &[usize], sort: (usize, bool), enabled: bool) {
        self.visible = None;
        self.headers.clear();
        if !enabled {
            self.open.clear();
            return;
        }
        let mut by_name = HashMap::new();
        for &id in order {
            let key = data.rows[id][0].raw().to_lowercase();
            let i = *by_name.entry(key.clone()).or_insert_with(|| {
                self.headers.push(Group {
                    key,
                    ids: vec![],
                    cells: vec![],
                });
                self.headers.len() - 1
            });
            self.headers[i].ids.push(id);
        }
        if self.open.len() > 512 {
            self.open.retain(|key| by_name.contains_key(key));
        }
        for g in &mut self.headers {
            let first = &data.rows[g.ids[0]];
            if g.ids.len() == 1 {
                continue;
            }
            for (i, &(name, _)) in data.headers.iter().enumerate() {
                use Cell::*;
                let mut cells = g.ids.iter().map(|&id| &data.rows[id][i]);
                // Peak times are independent, and new/exited members have no
                // comparable delta. Do not turn a partial change into a total.
                g.cells.push(match name {
                    "进程名" => first[i].clone(),
                    "PID" | "工作集峰值" => Missing,
                    "状态" | "会话" => {
                        if cells.all(|v| v.cmp(&first[i]).is_eq()) {
                            first[i].clone()
                        } else {
                            Missing
                        }
                    }
                    _ => cells
                        .fold(None, |acc, v| match (acc, v) {
                            (acc, Missing) if !name.ends_with("变化") => acc,
                            (None, v) => Some(v.clone()),
                            (Some(Bytes(x)), Bytes(y)) => Some(Bytes(x.saturating_add(*y))),
                            (Some(Count(x)), Count(y)) => Some(Count(x.saturating_add(*y))),
                            (Some(Change(x)), Change(y)) => Some(Change(x.saturating_add(*y))),
                            _ => Some(Missing),
                        })
                        .unwrap_or(Missing),
                });
            }
        }
        if sort.0 < data.headers.len() {
            fn value<'a>(data: &'a Table, g: &'a Group, i: usize) -> &'a Cell {
                if g.ids.len() == 1 {
                    &data.rows[g.ids[0]][i]
                } else {
                    &g.cells[i]
                }
            }
            self.headers.sort_by(|a, b| {
                let x = value(data, a, sort.0);
                let y = value(data, b, sort.0);
                let blank = |v: &Cell| matches!(v, Cell::Missing | Cell::Unknown);
                blank(x)
                    .cmp(&blank(y))
                    .then_with(|| if sort.1 { y.cmp(x) } else { x.cmp(y) })
            });
        }
        let mut visible = Vec::with_capacity(order.len());
        for (i, g) in self.headers.iter().enumerate() {
            if g.ids.len() == 1 {
                visible.push(Item::Row(g.ids[0], false));
                continue;
            }
            visible.push(Item::Header(i));
            if self.open.contains(&g.key) {
                visible.extend(g.ids.iter().map(|&id| Item::Row(id, true)));
            }
        }
        self.visible = Some(visible);
    }
}

impl Atlas {
    pub(super) fn process_details(&self, id: usize, cx: &mut Context<Self>) -> Option<Div> {
        let key = self.data.processes.get(id)?.key;
        let locate = |s: &core::Sample| s.processes.iter().position(|p| (p.pid, p.started) == key);
        let current = locate(&self.snap.system).map(|i| &self.snap.system.processes[i]);
        let previous = self
            .base
            .as_ref()
            .and_then(|s| locate(s).map(|i| &s.processes[i]));
        let proc = current.or(previous)?;
        let p = colors(self.dark);
        let mut cache = self.monitor.recent_curve.borrow_mut();
        if self.live.is_none() && cache.as_ref().is_none_or(|(k, _)| *k != key) {
            *cache = Some((
                key,
                self.recent
                    .process_history(key)
                    .into_iter()
                    .map(|(t, v)| (t, v.clone()))
                    .collect(),
            ));
        }
        let history = cache
            .as_ref()
            .filter(|_| self.live.is_none())
            .map_or(&[][..], |(_, h)| h.as_slice());
        let reference = if self.base.is_some() {
            previous
        } else {
            history
                .first()
                .filter(|_| history.len() > 1)
                .map(|(_, p)| p)
        };
        let pair = |title: &'static str, value: String| {
            row()
                .w_full()
                .child(text(title, 12.5, p.muted))
                .child(spacer())
                .child(bold(value, 13., p.ink))
        };
        let change = |v: u64, old: Option<u64>| {
            if current.is_some() {
                old.map_or_else(
                    || "—".into(),
                    |o| Cell::Change(v as i128 - o as i128).display(),
                )
            } else {
                "—".into()
            }
        };
        let count = |value: u32, old: Option<u32>| match old {
            Some(o) if current.is_some() => {
                format!("{}  ({:+})", number(value as u64), value as i64 - o as i64)
            }
            _ => number(value as u64),
        };
        let status = if current.is_none() {
            "已退出 · 基线数据"
        } else if self.live.is_some() {
            "只读快照"
        } else if self.paused {
            "已暂停"
        } else {
            "实时"
        };
        let mut body = column()
            .gap(px(7.))
            .w_full()
            .px(px(15.))
            .pb(px(12.))
            .child(text(
                format!(
                    "PID {}   ·   会话 {}   ·   {status}",
                    proc.pid, proc.session
                ),
                12.,
                p.muted,
            ))
            .child(
                row()
                    .gap(px(8.))
                    .child(bold(bytes(proc.working_set), 22., p.ink))
                    .child(text("工作集", 12., p.muted)),
            );
        if history.len() >= 2 {
            let start = history[0].0;
            let span = history.last()?.0.saturating_sub(start).max(1);
            let lo = history.iter().map(|(_, p)| p.working_set).min()?;
            let hi = history.iter().map(|(_, p)| p.working_set).max()?;
            let range = (hi - lo).max(1);
            let pts = history
                .iter()
                .map(|(t, pr)| {
                    (
                        model::fraction(t - start, span),
                        if lo == hi {
                            0.5
                        } else {
                            0.10 + 0.80 * model::fraction(pr.working_set - lo, range)
                        },
                    )
                })
                .collect();
            body = body
                .child(div().h(px(76.)).w_full().flex_none().child(graphs::plot(
                    vec![pts],
                    p.accent,
                    Some(p.border),
                )))
                .child(
                    row()
                        .justify_between()
                        .child(text(local_time(start, false), 11., p.muted))
                        .child(text(local_time(start + span, false), 11., p.muted)),
                );
        } else {
            body = body.child(text(
                if self.live.is_some() {
                    "快照未记录进程曲线"
                } else {
                    "暂无连续样本"
                },
                12.,
                p.muted,
            ));
        }
        body = body
            .child(pair("私有工作集", bytes(proc.private_ws)))
            .child(pair("私有提交", bytes(proc.private_commit)))
            .child(pair("工作集峰值", bytes(proc.peak_ws)))
            .child(pair("缺页次数", number(proc.faults as u64)))
            .child(div().w_full().h(px(1.)).bg(p.border))
            .child(bold(
                if current.is_none() {
                    "基线记录"
                } else if self.base.is_some() {
                    "与基线相比"
                } else if history.len() >= 2 {
                    "与曲线起点相比"
                } else {
                    "采样详情"
                },
                13.,
                p.ink,
            ))
            .child(pair(
                "工作集变化",
                change(proc.working_set, reference.map(|p| p.working_set)),
            ))
            .child(pair(
                "私有提交变化",
                change(proc.private_commit, reference.map(|p| p.private_commit)),
            ))
            .child(pair(
                "私有工作集变化",
                change(proc.private_ws, reference.map(|p| p.private_ws)),
            ))
            .child(pair(
                "线程",
                count(proc.threads, reference.map(|p| p.threads)),
            ))
            .child(pair(
                "句柄",
                count(proc.handles, reference.map(|p| p.handles)),
            ));
        if self.live.is_none() && current.is_some() {
            let name = proc.name.to_lowercase();
            let limit = self.prefs.studio.watches.get(&name);
            let mut actions = row().flex_wrap().gap(px(5.));
            for (i, (v, n)) in [
                (0, "仅关注"),
                (512, "512 MiB"),
                (1024, "1 GiB"),
                (2048, "2 GiB"),
                (4096, "4 GiB"),
                (8192, "8 GiB"),
            ]
            .into_iter()
            .enumerate()
            {
                actions = actions.child(self.setting_chip(
                    p,
                    "watch-limit",
                    i,
                    n,
                    limit == Some(&v),
                    Cmd::Studio(studio::Edit::Limit(v)),
                    cx,
                ));
            }
            body = body
                .child(
                    row()
                        .child(bold("同名工作集预警", 13., p.ink))
                        .child(spacer())
                        .child(self.btn(
                            "pin-name",
                            Cmd::Studio(studio::Edit::Watch),
                            "",
                            if limit.is_some() {
                                "取消关注"
                            } else {
                                "关注"
                            },
                            "",
                            cx,
                        )),
                )
                .child(actions);
            if let Some((_, _, growth)) = self.monitor.rising.iter().find(|(id, _, _)| *id == key) {
                body = body.child(text(
                    format!("10 分钟私有提交持续增长 +{}", bytes(*growth)),
                    12.,
                    p.accent,
                ));
            }
        }
        Some(
            column()
                .relative()
                .w(px(self.prefs.studio.detail as f32))
                .max_w(relative(0.53))
                .ml(px(10.))
                .flex_none()
                .rounded(px(self.prefs.studio.radius as f32))
                .overflow_hidden()
                .border_1()
                .border_color(p.border)
                .bg(p.card)
                .child(
                    row()
                        .pl(px(15.))
                        .pr(px(6.))
                        .h(px(46.))
                        .flex_none()
                        .child(
                            bold(proc.name.clone(), 15., p.ink)
                                .truncate()
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(self.btn(
                            "details-close",
                            Cmd::CloseDetails,
                            "\u{e711}",
                            "",
                            "关闭详情  Esc",
                            cx,
                        )),
                )
                .child(
                    div()
                        .id(("process-info", key.0 as usize))
                        .overflow_y_scrollbar()
                        .flex_1()
                        .min_h_0()
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(6.))
                        .cursor_col_resize()
                        .hover(move |s| s.bg(p.accent.opacity(0.35)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|a, e: &MouseDownEvent, _, cx| {
                                a.studio.drag = Some(studio::Drag::Pane(
                                    e.position.x.into(),
                                    a.prefs.studio.detail as f32,
                                ));
                                cx.stop_propagation();
                            }),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Groups, Item, Table};
    use crate::core;
    #[test]
    fn grouped_rows_are_sorted_filtered_and_expandable() {
        let mut s = core::Sample::default();
        for (pid, name, ws) in [(1, "App", 10), (2, "app", 11), (3, "Other", 19)] {
            s.processes.push(core::Process {
                pid,
                name: name.into(),
                working_set: ws,
                ..Default::default()
            });
        }
        let mut t = Table::default();
        t.add_processes(&s, None);
        let mut g = Groups::default();
        let order = t.order("", (2, true), None);
        g.refresh(&t, &order, (2, true), true);
        assert_eq!(g.headers[0].cells[2].raw(), "21");
        assert_eq!(g.visible.as_ref().unwrap().len(), 2);
        g.toggle("app");
        g.refresh(&t, &order, (2, true), true);
        assert_eq!(
            g.visible.unwrap(),
            [
                Item::Header(0),
                Item::Row(1, true),
                Item::Row(0, true),
                Item::Row(2, false)
            ]
        );
        assert_eq!(order, [2, 1, 0]);
        let mut g = Groups::default();
        g.refresh(&t, &[0, 2], (2, true), true);
        assert_eq!(
            g.visible.unwrap(),
            [Item::Row(2, false), Item::Row(0, false)]
        );
    }
}
