//! A shared scrolling plane keeps numeric headings aligned with the cells.
//! Only the visible rows are materialized. Live process icons are loaded off-thread.
//! Unavailable and offline entries use a glyph.
use super::{Atlas, Cmd};
use crate::accent;
use crate::model::{Cell, View, font_px, font_scale, number};
use gpui_kit::{
    component::{
        scroll::{Scrollbar, ScrollbarMode},
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use std::ops::Range;

const HEAD: f32 = 37.;

#[derive(Clone, Copy)]
struct Colors {
    dark: bool,
    surface: Rgba,
    border: Rgba,
    ink: Rgba,
    muted: Rgba,
    accent: Rgba,
    hover: Rgba,
    selection: Rgba,
    header: Rgba,
    increase: Rgba,
    decrease: Rgba,
    warn: Rgba,
}

impl Colors {
    fn new(dark: bool) -> Self {
        let pick = |night, day| rgb(if dark { night } else { day });
        Self {
            dark,
            surface: pick(0x282828, 0xffffff),
            border: pick(0x3d3d3d, 0xe5e5e5),
            ink: pick(0xf5f5f5, 0x191919),
            muted: pick(0xb4b4b4, 0x606060),
            accent: rgb(accent::accent(dark)),
            hover: pick(0x353535, 0xf4f5f6),
            selection: rgb(accent::selection(dark)),
            header: pick(0x2d2d2d, 0xfafafa),
            increase: pick(0xffaa87, 0xa33914),
            decrease: pick(0x6ad7aa, 0x00764b),
            warn: pick(0xffd34e, 0xb37b00),
        }
    }

    fn heat(self, bytes: u64) -> Rgba {
        // A fixed scale keeps colors comparable when the user filters the grid.
        let strength = ((bytes as f32 / 1_073_741_824.).min(1.)).sqrt();
        let alpha = if self.dark { 0.27 } else { 0.20 };
        Rgba {
            a: strength * alpha,
            ..self.accent
        }
    }
}

fn symbol(code: &'static str, color: Rgba, size: f32) -> Div {
    div()
        .flex_shrink_0()
        .font_family(crate::icons::family())
        .text_size(font_px(size))
        .text_color(color)
        .child(code)
}

fn badge(name: &str, view: View, colors: Colors) -> Div {
    let (code, tint) = if view.files() {
        ("\u{e8a5}", colors.accent)
    } else {
        let tint = |night, day| rgb(if colors.dark { night } else { day });
        match name.to_ascii_lowercase().as_str() {
            "system" | "registry" | "secure system" | "memory compression" | "dwm.exe" => {
                ("\u{e770}", colors.accent)
            }
            "svchost.exe" | "services.exe" | "lsass.exe" | "wininit.exe" => {
                ("\u{e713}", colors.muted)
            }
            "explorer.exe" => ("\u{ed25}", tint(0xffc15d, 0xa75a00)),
            "chrome.exe" | "msedge.exe" | "msedgewebview2.exe" | "firefox.exe" | "brave.exe" => {
                ("\u{e774}", tint(0x56d5b3, 0x00816a))
            }
            "cmd.exe" | "powershell.exe" | "pwsh.exe" | "windowsterminal.exe" | "conhost.exe" => {
                ("\u{e756}", tint(0xc5afff, 0x7055b8))
            }
            _ => ("\u{ed35}", colors.accent),
        }
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(21.))
        .mr(px(8.))
        .rounded(px(4.))
        .bg(Rgba { a: 0.10, ..tint })
        .child(symbol(code, tint, 14.))
}

fn width(view: View, name: &str, preferred: f32) -> f32 {
    let scale = font_scale();
    let base = width_at_100(view, name, preferred);
    base * scale
}

fn width_at_100(view: View, name: &str, preferred: f32) -> f32 {
    if view != View::Processes {
        return preferred;
    }
    match name {
        "进程名" => 195.,
        "PID" => 69.,
        "线程" | "会话" => 63.,
        "句柄" => 70.,
        "缺页次数" => 102.,
        "工作集变化" | "私有提交变化" | "私有工作集变化" | "基线工作集" => {
            preferred
        }
        _ => 106.,
    }
}

fn column(index: usize, actual: f32) -> Div {
    div()
        .flex()
        .items_center()
        .h_full()
        .flex_shrink_0()
        .flex_grow(if index == 0 { 0. } else { 1. })
        .w(px(actual))
        .overflow_hidden()
        .px(px(if index == 0 { 13. } else { 10. }))
        .whitespace_nowrap()
}

fn left_aligned(index: usize, cell: Option<&Cell>) -> bool {
    index == 0 || matches!(cell, Some(Cell::Text(_) | Cell::Address(_)))
}

impl Atlas {
    fn col_width(&self, name: &str, w: f32) -> f32 {
        if self.view == View::Processes
            && let Some(&value) = self.prefs.studio.widths.get(name)
        {
            return value as f32;
        }
        width(self.view, name, w)
    }
    pub(super) fn grid(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = Colors::new(self.dark);
        let view = self.view;
        let mut head = div()
            .flex()
            .w_full()
            .h(px(HEAD))
            .flex_shrink_0()
            .bg(colors.header)
            .border_b_1()
            .border_color(colors.border)
            .text_size(font_px(13.))
            .text_color(colors.muted);
        let mut table_width = 0.;
        let freeze = view == View::Processes && self.prefs.studio.freeze;
        let mut sticky = None;
        for (i, &(name, w)) in self.data.headers.iter().enumerate() {
            let left = left_aligned(i, self.data.rows.first().and_then(|row| row.get(i)));
            let sorted = i == self.sort.0;
            let arrow = if self.sort.1 { "\u{e70d}" } else { "\u{e70e}" };
            if view == View::Processes && self.prefs.studio.columns.iter().any(|s| s == name) {
                continue;
            }
            let actual = self.col_width(name, w);
            table_width += actual;
            let label = div().min_w_0().truncate().child(name);
            let title = column(i, actual)
                .relative()
                .id(("atlas-sort", i))
                .cursor_pointer()
                .gap(px(5.))
                .hover(move |s| s.bg(colors.hover).text_color(colors.ink))
                .when(!left, |d| d.justify_end())
                .when(sorted, |d| {
                    d.text_color(colors.accent).font_weight(FontWeight::MEDIUM)
                })
                .when(sorted && !left, |d| {
                    d.child(symbol(arrow, colors.accent, 10.))
                })
                .child(label)
                .when(i == 0 && self.has_thread_alerts(), |d| {
                    d.child(
                        div()
                            .id("thread-alert-warning")
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(colors.warn.opacity(0.15)))
                            .tooltip(|w, cx| Tooltip::new("查看无响应的窗口线程").build(w, cx))
                            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                w.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(|atlas, _, w, cx| {
                                cx.stop_propagation();
                                atlas.command(Cmd::ShowThreadAlert, w, cx);
                            }))
                            .child(symbol("\u{e7ba}", colors.warn, 16.)),
                    )
                })
                .when(sorted && left, |d| {
                    d.child(symbol(arrow, colors.accent, 10.))
                })
                .on_click(cx.listener(move |atlas, _, _, cx| {
                    atlas.sort_column(i);
                    cx.notify();
                }));
            let title = title.when(view == View::Processes, |d| {
                d.child(
                    div()
                        .id(("resize-column", i))
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(6.))
                        .cursor_col_resize()
                        .hover(move |s| s.bg(colors.accent.opacity(0.4)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |a, e: &MouseDownEvent, _, cx| {
                                a.studio.drag = Some(crate::studio::Drag::Column(
                                    name,
                                    e.position.x.into(),
                                    actual,
                                ));
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_click(|_, _, cx| cx.stop_propagation()),
                )
            });
            if i == 0 && freeze {
                head = head.child(div().w(px(actual)).flex_none());
                sticky = Some(
                    title
                        .absolute()
                        .left(-self.horizontal.offset().x)
                        .bg(colors.header),
                );
            } else {
                head = head.child(title);
            }
        }
        if let Some(v) = sticky {
            head = head.relative().child(v);
        }
        let rows = uniform_list(
            ("atlas-rows", view as usize),
            self.groups
                .visible
                .as_ref()
                .map_or(self.order.len(), Vec::len),
            cx.processor(move |atlas, range: Range<usize>, _, cx| {
                range
                    .map(|pos| {
                        let item = atlas.groups.visible.as_ref().map_or_else(
                            || crate::insights::Item::Row(atlas.order[pos], false),
                            |rows| rows[pos],
                        );
                        atlas.grid_row(item, colors, cx)
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .w_full()
        .flex_1()
        .min_h_0();

        let content = div()
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(table_width))
            .flex_shrink_0()
            .child(head)
            .child(rows);
        let track = div()
            .id(("atlas-x-track", view as usize))
            .size_full()
            .overflow_y_hidden()
            .overflow_x_scroll()
            .track_scroll(&self.horizontal)
            .child(content);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .rounded(px(self.prefs.studio.radius as f32))
            .overflow_hidden()
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .text_color(colors.ink)
            .child(track)
            .when(self.order.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .top(px(HEAD))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(font_px(14.))
                        .text_color(colors.muted)
                        .child(if self.data.rows.is_empty() {
                            "暂无记录"
                        } else {
                            "没有匹配的记录"
                        }),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(HEAD))
                    .bottom(px(9.))
                    .right_0()
                    .w(Scrollbar::width())
                    .child(
                        Scrollbar::vertical(&self.scroll)
                            .viewport_from_layout()
                            .mode(ScrollbarMode::Hover),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right(px(9.))
                    .h(Scrollbar::width())
                    .child(
                        Scrollbar::horizontal(&self.horizontal)
                            .viewport_from_layout()
                            .mode(ScrollbarMode::Hover),
                    ),
            )
    }

    fn grid_row(
        &self,
        item: crate::insights::Item,
        colors: Colors,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        use crate::insights::Item;
        let (id, nested, group) = match item {
            Item::Row(id, nested) => (id, nested, None),
            Item::Header(i) => (
                self.data.rows.len() + i,
                false,
                Some(&self.groups.headers[i]),
            ),
        };
        let key = group.map(|g| g.key.clone());
        let view = self.view;
        let selected = self.selection == Some(id);
        let anim = if view == View::Processes && group.is_none() && !self.prefs.group_processes {
            self.studio
                .moves
                .get(&self.data.processes[id].key)
                .copied()
                .unwrap_or_default()
        } else {
            (0, 0)
        };
        let height = self.prefs.studio.height();
        let remaining = 1. - self.studio.progress;
        let mut row = div()
            .id(("atlas-record", id))
            .relative()
            .flex()
            .w_full()
            .h(px(height))
            .top(px(anim.0.clamp(-3, 3) as f32 * height * remaining))
            .text_size(font_px(13.5))
            .text_color(colors.ink)
            .when(selected, |d| d.bg(colors.selection))
            .when(!selected, |d| d.hover(move |s| s.bg(colors.hover)))
            .when(view == View::Processes, |d| d.cursor_pointer())
            .when(group.is_some(), |d| d.font_weight(FontWeight::SEMIBOLD))
            .on_click(cx.listener(move |atlas, event: &ClickEvent, w, cx| {
                if let Some(key) = &key {
                    if event.click_count() == 1 {
                        if atlas.groups.open.contains(key)
                            && let Some(id) = atlas.selection
                            && atlas
                                .groups
                                .headers
                                .iter()
                                .any(|g| &g.key == key && g.ids.contains(&id))
                        {
                            atlas.details = false;
                            atlas.selection = None;
                        }
                        atlas.groups.toggle(key);
                        atlas.reorder();
                    }
                } else {
                    atlas.select_row(id, event.click_count() == 2, w, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |atlas, e: &MouseDownEvent, _, cx| {
                    if view == View::Processes
                        && let Some(proc) = atlas.data.processes.get(id)
                    {
                        atlas.studio.popup =
                            Some((e.position, proc.key, atlas.data.rows[id][0].raw()));
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if let Some(g) = id
                        .checked_sub(atlas.data.rows.len())
                        .and_then(|i| atlas.groups.headers.get(i))
                    {
                        let text = g
                            .cells
                            .iter()
                            .map(Cell::display)
                            .collect::<Vec<_>>()
                            .join("\t");
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        atlas.note("已复制分组汇总");
                    } else {
                        atlas.copy_row(id, cx);
                    }
                    cx.notify();
                }),
            );
        let record = group.map_or_else(|| &self.data.rows[id], |g| &g.cells);
        let freeze = view == View::Processes && self.prefs.studio.freeze;
        let mut sticky = None;
        for (i, (&(name, w), cell)) in self.data.headers.iter().zip(record).enumerate() {
            let left = left_aligned(i, Some(cell));
            let label = if name == "PID" {
                cell.raw()
            } else {
                cell.display()
            };
            if view == View::Processes && self.prefs.studio.columns.iter().any(|c| c == name) {
                continue;
            }
            let actual = self.col_width(name, w);
            let mut part = column(i, actual)
                .when(!left, |d| d.justify_end())
                .when(i == 0 && nested, |d| d.pl(px(34.)))
                .when(i == 0 && group.is_some(), |d| {
                    let g = group.unwrap();
                    let glyph = if self.groups.open.contains(&g.key) {
                        "\u{e70d}"
                    } else {
                        "\u{e76c}"
                    };
                    d.child(symbol(glyph, colors.muted, 11.).mr(px(7.)))
                })
                .when(i == 0 && (view == View::Processes || view.files()), |d| {
                    let first = group.map_or(id, |g| g.ids[0]);
                    if view == View::Processes
                        && self.live.is_none()
                        && let Some(image) = self.app_icons.get(self.data.processes[first].key)
                    {
                        d.child(img(image).size(px(21.)).mr(px(8.)).flex_none())
                    } else {
                        d.child(badge(&label, view, colors))
                    }
                });
            match cell {
                Cell::Change(delta) if *delta > 0 => part = part.text_color(colors.increase),
                Cell::Change(delta) if *delta < 0 => part = part.text_color(colors.decrease),
                Cell::Text(_) if name == "状态" && label == "新启动" => {
                    part = part.text_color(colors.accent)
                }
                Cell::Text(_) if name == "状态" && label == "已退出" => {
                    part = part.text_color(colors.muted)
                }
                Cell::Missing | Cell::Bytes(0) => part = part.text_color(colors.muted),
                Cell::Bytes(bytes) if view == View::Processes && !selected && self.prefs.heat => {
                    part = part.bg(colors.heat(*bytes))
                }
                Cell::Ratio(f) if *f > 0. => {
                    part = part.relative().child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .bottom(px(6.))
                            .left_0()
                            .w(relative(f.clamp(0., 1.)))
                            .rounded(px(3.))
                            .bg(Rgba {
                                a: 0.16,
                                ..colors.accent
                            }),
                    );
                }
                _ => {}
            }
            let tip = match cell {
                Cell::Bytes(n) if *n > 0 => Some(format!("{} 字节", number(*n))),
                Cell::Text(_) if view.files() && i == 0 => record.last().map(Cell::display),
                Cell::Text(_) if label.len() > 12 => Some(label.clone()),
                _ => None,
            };
            let text = div()
                .min_w_0()
                .truncate()
                .when(!left, |d| d.text_right())
                .child(label);
            if i == 0
                && view == View::Processes
                && self
                    .prefs
                    .studio
                    .watches
                    .contains_key(&cell.raw().to_lowercase())
            {
                part = part.child(div().mr(px(3.)).text_color(colors.accent).child("★"));
            }
            if i == 2 && anim.1 != 0 && remaining > 0. {
                part = part.bg(if anim.1 > 0 {
                    rgb(0xe79436)
                } else {
                    rgb(0x2aae93)
                }
                .opacity(0.24 * remaining));
            }
            let mut part = part.child(text);
            if i == 0
                && let Some(g) = group
            {
                part = part.child(
                    div()
                        .ml(px(5.))
                        .px(px(5.))
                        .rounded(px(4.))
                        .text_size(font_px(11.))
                        .text_color(colors.accent)
                        .bg(colors.selection)
                        .child(g.ids.len().to_string()),
                );
            }
            let part = part.id(("atlas-cell", i)).when_some(tip, |d, tip| {
                d.tooltip(move |window, cx| {
                    Tooltip::new(tip.clone()).max_w(px(620.)).build(window, cx)
                })
            });
            if freeze && i == 0 {
                row = row.child(div().w(px(actual)).flex_none());
                sticky = Some(
                    part.absolute()
                        .left(-self.horizontal.offset().x)
                        .bg(if selected {
                            colors.selection
                        } else {
                            colors.surface
                        }),
                );
            } else {
                row = row.child(part);
            }
        }
        if let Some(d) = sticky {
            row = row.child(d);
        }
        row.when(selected, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(7.))
                    .bottom(px(7.))
                    .w(px(3.))
                    .rounded(px(2.))
                    .bg(colors.accent),
            )
        })
    }
}
