use super::*;
use crate::accent;
use crate::prefs::RibbonMode;
use Cmd::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    popover::Popover,
};

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub body: Rgba,
    pub card: Rgba,
    pub border: Rgba,
    pub ink: Rgba,
    pub muted: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    pub warn: Rgba,
    pub good: Rgba,
}
pub(super) fn colors(dark: bool) -> Palette {
    let tone = |night, day| rgb(if dark { night } else { day });
    Palette {
        body: tone(0x202020, 0xf3f3f3),
        card: tone(0x282828, 0xffffff),
        border: tone(0x3d3d3d, 0xe2e2e2),
        ink: tone(0xf5f5f5, 0x191919),
        muted: tone(0xb4b4b4, 0x606060),
        hover: tone(0x383838, 0xeaeaea),
        selected: tone(0x393939, 0xe5e5e5),
        accent: rgb(accent::accent(dark)),
        on_accent: rgb(accent::on_accent(dark)),
        warn: tone(0xffc777, 0x955408),
        good: tone(0x6ddba2, 0x11855a),
    }
}
pub(super) fn theme(dark: bool, font: &str, cx: &mut App) {
    gpui_kit::component::Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let p = colors(dark);
    gpui_kit::component::Theme::update(cx, |t| {
        t.font_family = font.to_string().into();
        t.font_size = px(14.);
        t.background = p.body.into();
        t.foreground = p.ink.into();
        t.border = p.border.into();
        t.title_bar = p.body.into();
        t.title_bar_border = p.body.into();
        t.muted_foreground = p.muted.into();
        t.primary = p.accent.into();
        t.primary_foreground = p.on_accent.into();
        t.secondary_foreground = p.ink.into();
        t.secondary_hover = p.selected.into();
        t.input = p.border.into();
        t.ring = p.accent.into();
        t.radius = px(6.);
        t.radius_lg = px(8.);
    });
}
pub(super) fn compact(s: Size<Pixels>) -> bool {
    s.width < px(738.)
}
pub(super) fn row() -> Div {
    div().flex().items_center()
}
pub(super) fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub(super) fn spacer() -> Div {
    div().flex_1().min_w_0()
}
pub(super) fn icon(s: &'static str, n: f32) -> Div {
    div()
        .font_family(super::icons::family())
        .text_size(model::font_px(n))
        .line_height(model::font_px(n + 4.))
        .flex_none()
        .child(s)
}
pub(super) fn text(t: impl Into<SharedString>, size: f32, c: Rgba) -> Div {
    div()
        .text_size(model::font_px(size))
        .line_height(model::font_px(size + 6.))
        .text_color(c)
        .whitespace_nowrap()
        .child(t.into())
}
pub(super) fn bold(t: impl Into<SharedString>, size: f32, c: Rgba) -> Div {
    text(t, size, c).font_weight(FontWeight::SEMIBOLD)
}
pub(super) fn divider(p: Palette) -> Div {
    div().h(px(18.)).w(px(1.)).mx(px(5.)).bg(p.border)
}
impl Atlas {
    pub(super) fn btn(
        &self,
        id: &'static str,
        cmd: Cmd,
        glyph: &'static str,
        label: impl Into<SharedString>,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = colors(self.dark);
        let label = label.into();
        let filled = matches!(cmd, CloseHide | UpdateNow)
            || matches!(cmd, Review | Run | Live | Clean(false)
                if self.panel.is_none() || matches!(cmd, Review | Run));
        let active = matches!(cmd,GroupProcesses if self.prefs.group_processes)
            || matches!(cmd,Pin if self.pinned)
            || matches!(cmd,Base if self.base.is_some());
        let disabled = match cmd {
            Review | Run => !self.can_review(),
            Batch(-1) => self.batch == 0,
            Batch(1) => self.batch + 1 >= self.batches(),
            Save | Open | Export | Compare => self.job.is_some(),
            Refresh => self.job.is_some() && (self.view.files() || self.view.physical()),
            _ => false,
        };
        let base = row()
            .id(id)
            .flex_none()
            .h(px(33.))
            .justify_center()
            .gap(px(8.))
            .rounded(px(5.))
            .when(label.is_empty(), |d| d.w(px(34.)))
            .when(!label.is_empty(), |d| d.px(px(11.)))
            .when(filled, |d| d.bg(p.accent).text_color(p.on_accent))
            .when(active, |d| d.bg(p.selected).text_color(p.accent))
            .when(!glyph.is_empty(), |d| d.child(icon(glyph, 15.)))
            .when(!label.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(model::font_px(13.5))
                        .whitespace_nowrap()
                        .child(label),
                )
            })
            .when(!hint.is_empty(), |d| {
                d.tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            });
        if disabled {
            return base.opacity(0.45);
        }
        base.cursor_pointer()
            .hover(move |s| {
                if filled {
                    s.opacity(0.87)
                } else {
                    s.bg(p.hover)
                }
            })
            .active(|s| s.opacity(0.68))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |a, _, w, cx| a.command(cmd, w, cx)))
    }
    fn titlebar(&self, mini: bool, s: Size<Pixels>, cx: &mut Context<Self>) -> TitleBar {
        let p = colors(self.dark);
        let mut body = row()
            .flex_1()
            .h_full()
            .pl(px(16.))
            .pr(px(12.))
            .gap(px(4.))
            .child(
                row()
                    .gap(px(10.))
                    .w(px(if mini {
                        128.
                    } else if s.width < px(890.) {
                        153.
                    } else {
                        218.
                    }))
                    .child(img(self.logo.clone()).size(px(24.)))
                    .child(bold("YukiLume", 14., p.ink).font_family("Segoe UI")),
            )
            .child(spacer());
        if !mini && self.view != View::Overview && !self.settings_open {
            body = body.child(
                div()
                    .id("searchbox")
                    .occlude()
                    .w((s.width * 0.32).min(px(412.)))
                    .child(
                        Input::new(&self.search)
                            .cleanable(true)
                            .prefix(icon("\u{e721}", 15.).text_color(p.muted))
                            .bg(p.card)
                            .h(px(33.))
                            .rounded(px(6.)),
                    ),
            );
        }
        body = body.child(spacer());
        if !mini && s.width >= px(820.) {
            body = body.child(self.btn(
                "theme",
                Theme,
                if self.dark { "\u{e706}" } else { "\u{e708}" },
                "",
                "切换浅色或深色",
                cx,
            ));
        }
        if self.tray_ready() {
            body = body.child(self.btn("tray", Tray, "\u{e896}", "", "隐藏到系统托盘", cx));
        }
        body = body
            .child(self.btn(
                "pin",
                Pin,
                if self.pinned { "\u{e77a}" } else { "\u{e718}" },
                "",
                "窗口置顶",
                cx,
            ))
            .child(self.btn(
                "mini",
                Mini,
                if mini { "\u{e740}" } else { "\u{e73f}" },
                "",
                if mini { "展开窗口" } else { "迷你模式" },
                cx,
            ));
        TitleBar::new()
            .h(px(53.))
            .border_b_0()
            .bg(Rgba { a: 0.0, ..p.body })
            .child(body)
    }
    fn nav_row(
        &self,
        id: &'static str,
        cmd: Cmd,
        glyph: &'static str,
        name: &'static str,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = colors(self.dark);
        let narrow = width < 61.;
        let selected = match cmd {
            Nav(v) => !self.settings_open && self.view == v,
            Settings => self.settings_open,
            _ => false,
        };
        row()
            .id(id)
            .relative()
            .flex_none()
            .h(px(39.))
            .w_full()
            .rounded(px(5.))
            .cursor_pointer()
            .when(selected && cmd == Settings, |d| {
                d.bg(p.selected).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(11.))
                        .w(px(3.))
                        .h(px(17.))
                        .rounded(px(2.))
                        .bg(p.accent),
                )
            })
            .when(!selected, |d| d.hover(move |s| s.bg(p.hover)))
            .active(|s| s.opacity(0.75))
            .child(
                row()
                    .w(px(43.))
                    .flex_none()
                    .justify_center()
                    .child(icon(glyph, 16.).text_color(if selected { p.accent } else { p.ink })),
            )
            .when(!narrow, |d| {
                d.child(text(name, 13.5, p.ink).opacity(((width - 75.) / 111.).clamp(0., 1.)))
            })
            .when(narrow, |d| {
                d.tooltip(move |w, cx| Tooltip::new(name).build(w, cx))
            })
            .on_click(cx.listener(move |a, _, w, cx| a.command(cmd, w, cx)))
    }
    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        use View::*;
        let p = colors(self.dark);
        let bar = || {
            div()
                .h(px(1.))
                .bg(p.border)
                .mx(px(10.))
                .my(px(6.))
                .flex_none()
        };
        let mut left = column()
            .w_full()
            .overflow_hidden()
            .flex_none()
            .h_full()
            .px(px(8.))
            .pb(px(9.))
            .gap(px(3.))
            .child(self.nav_row("collapse", Collapse, "\u{e700}", "导航", 60., cx));
        // The eight views share a single spring, including the space taken by
        // the two separators. Keep settings in its own bottom-aligned slot.
        let views = self.prefs.studio.views();
        let index = views
            .iter()
            .position(|v| *v == self.view)
            .unwrap_or_default();
        let top = index * 42 + usize::from(index >= 3) * 16 + usize::from(index >= 6) * 16;
        let indicator = div()
            .absolute()
            .left_0()
            .w_full()
            .h(px(39.))
            .rounded(px(5.))
            .bg(p.selected)
            .when(self.settings_open || !views.contains(&self.view), |v| {
                v.opacity(0.)
            })
            .with_spring(
                "main-nav-selection",
                motion::index_spring(top as f32 / 42.),
                |v, y| v.top(px((y * 42.).clamp(0., 326.))),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(11.))
                    .w(px(3.))
                    .h(px(17.))
                    .rounded(px(2.))
                    .bg(p.accent),
            );
        let mut items = column()
            .relative()
            .w_full()
            .flex_none()
            .gap(px(3.))
            .child(indicator);
        let icons = [
            ("process", Processes, "\u{e9d9}"),
            ("overview", Overview, "\u{e9f9}"),
            ("priority", Priority, "\u{e9d2}"),
            ("usage", Usage, "\u{e9d5}"),
            ("pages", Pages, "\u{e80a}"),
            ("ranges", Ranges, "\u{e8b1}"),
            ("files", Files, "\u{e8b7}"),
            ("details", Details, "\u{e8a5}"),
        ];
        for (i, v) in views.into_iter().enumerate() {
            let Some(&(id, _, glyph)) = icons.iter().find(|(_, view, _)| *view == v) else {
                continue;
            };
            if i == 3 || i == 6 {
                items = items.child(bar());
            }
            items = items.child(self.nav_row(id, Nav(v), glyph, v.title(), width, cx));
        }
        left = left.child(items).child(spacer());
        if self.live.is_none() {
            left = left.child(self.nav_row(
                "schedule",
                Clean(true),
                super::icons::clock(),
                if self.timer.enabled() {
                    "管理定时清理"
                } else {
                    "定时清理"
                },
                width,
                cx,
            ));
        }
        left.child(self.nav_row("settings", Settings, "\u{e713}", "设置", width, cx))
    }
    fn toolbar(&self, wide: bool, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let offline = self.live.is_some();
        let heavy = self.view.files() || self.view.physical();
        let mut bar = row()
            .h(px(57.))
            .flex_none()
            .gap(px(3.))
            .child(bold(self.view.title(), 20., p.ink))
            .child(spacer());
        if !offline && self.studio.history {
            return row()
                .h(px(57.))
                .flex_none()
                .child(bold("历史回放", 20., p.ink))
                .child(spacer())
                .child(text("本次运行  ·  最长保留 24 小时", 13., p.muted));
        }
        if !offline && matches!(self.view, View::Processes | View::Overview) {
            bar = bar.child(self.btn(
                "open-history",
                Studio(studio::Edit::History),
                "\u{e81c}",
                if wide && self.view == View::Overview {
                    "历史回放"
                } else {
                    ""
                },
                "历史回放 · 增长分析",
                cx,
            ));
        }
        if self.view == View::Processes {
            if !self.prefs.studio.watches.is_empty() || self.studio.only {
                bar = bar.child(self.btn(
                    "only-watch",
                    Studio(studio::Edit::WatchOnly),
                    if self.studio.only {
                        "\u{e735}"
                    } else {
                        "\u{e734}"
                    },
                    "",
                    "仅显示关注进程",
                    cx,
                ));
            }
            bar = bar.child(self.btn(
                "group-processes",
                GroupProcesses,
                "\u{e8a9}",
                if wide { "分组" } else { "" },
                "按同名进程分组 · 点击组行可展开 · 工作集含共享页",
                cx,
            ));
            bar = bar.child(self.btn(
                "compare",
                Compare,
                "\u{e8c8}",
                if wide { "对比快照" } else { "" },
                "选择两份快照对比进程  Ctrl+D",
                cx,
            ));
        }
        if offline {
            if self.view == View::Processes && self.base.is_some() {
                bar = bar.child(self.btn(
                    "clear-base",
                    Base,
                    "\u{e711}",
                    "",
                    "结束对比，保留较晚的快照",
                    cx,
                ));
            }
            bar = bar.child(self.btn("back", Live, "\u{e72b}", "返回实时", "", cx));
        } else {
            if self.view == View::Processes {
                let name = if self.base.is_some() {
                    "清除基线"
                } else {
                    "设置基线"
                };
                bar = bar.child(self.btn(
                    "base",
                    Base,
                    "\u{e9d9}",
                    if wide { name } else { "" },
                    "对比进程工作集变化",
                    cx,
                ));
            }
            if !heavy || self.paused {
                bar = bar.child(self.btn(
                    "pause",
                    Pause,
                    if self.paused { "\u{e768}" } else { "\u{e769}" },
                    if !wide {
                        ""
                    } else if self.paused {
                        "恢复"
                    } else {
                        "暂停"
                    },
                    "暂停或恢复实时采样",
                    cx,
                ));
            }
            let name = if heavy { "重新扫描" } else { "刷新" };
            bar = bar.child(self.btn(
                "refresh",
                Refresh,
                "\u{e72c}",
                if wide || heavy { name } else { "" },
                "刷新当前视图  F5",
                cx,
            ));
        }
        bar = bar
            .child(divider(p))
            .child(self.btn("open", Open, "\u{e8e5}", "", "打开快照  Ctrl+O", cx))
            .child(self.btn("save", Save, "\u{e74e}", "", "保存快照  Ctrl+S", cx))
            .child(self.btn(
                "export",
                Export,
                "\u{e898}",
                if wide { "导出" } else { "" },
                "导出当前表格为 CSV",
                cx,
            ));
        if !offline {
            bar = bar.child(divider(p)).child(self.btn(
                "clean",
                Clean(false),
                "\u{ea99}",
                "内存清理",
                "选择清理范围",
                cx,
            ));
        }
        bar
    }
    fn comparison_bar(&self, width: Pixels, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let mut bar = row().gap(px(3.)).flex_none().pb(px(10.)).flex_wrap();
        for (i, tab) in compare::Filter::ALL.into_iter().enumerate() {
            let selected = tab == self.filter;
            let color = if selected { p.accent } else { p.muted };
            bar = bar.child(
                row()
                    .id(("compare-filter", i))
                    .rounded(px(5.))
                    .px(px(9.))
                    .h(px(29.))
                    .gap(px(6.))
                    .cursor_pointer()
                    .when(selected, |b| b.bg(p.selected))
                    .when(!selected, |b| b.hover(move |b| b.bg(p.hover)))
                    .child(text(tab.label(), 13., if selected { color } else { p.ink }))
                    .child(bold(self.counts[i].to_string(), 12., color))
                    .on_click(cx.listener(move |a, _, w, cx| a.command(Filter(tab), w, cx))),
            );
        }
        if width >= px(1050.)
            && let Some(old) = &self.base
        {
            let used = |s: &core::Sample| s.total.saturating_sub(s.available) as i128;
            let change = Cell::Change(used(&self.snap.system) - used(old)).display();
            bar = bar
                .child(spacer())
                .child(text(format!("系统已用变化  {change}"), 13., p.muted));
        }
        bar
    }

    pub(super) fn context_info(&self) -> String {
        let mut lines = Vec::new();
        if let Some((_, path)) = &self.live {
            lines.push(format!("只读快照\n{}", path.display()));
        }
        if let Some(e) = &self.error {
            lines.push(e.clone());
        }
        lines.extend(self.snap.system.warnings.clone());
        if self.view.physical()
            && let Some(p) = &self.snap.physical
        {
            lines.push(format!(
                "物理页采集于 {}\n页大小    {}\n已读取    {} 页",
                local_time(p.at, true),
                bytes(p.data.page_size),
                number(p.data.pages.len() as u64)
            ));
            if let Some(warning) = &p.data.warning {
                lines.push(warning.clone());
            }
        }
        if self.view.files()
            && let Some(f) = &self.snap.files
        {
            lines.push(format!("映射采集于 {}\n扫描 {} 个进程，跳过 {} 个，其中部分读取 {} 个。\n驻留值按进程视图汇总，共享页面可能重复计入。",local_time(f.at,true),f.data.scanned,f.data.skipped,f.data.partial));
        }
        lines.push("单击进程查看详情，单击组行展开，右键复制。\nF5 刷新　Ctrl+F 搜索　Ctrl+S 保存快照　Ctrl+O 打开快照".to_owned());
        lines.join("\n\n")
    }
    fn counter(&self) -> String {
        if let Some(t) = self.timer.remaining() {
            format!("下次清理  {:02}:{:02}", t / 60, t % 60)
        } else {
            "定时清理".into()
        }
    }
    fn interval_picker(&self, p: Palette, cx: &mut Context<Self>) -> Popover {
        let entity = cx.entity();
        let current = self.interval;
        let mut options = column().gap(px(2.)).w_full();
        for seconds in prefs::INTERVALS {
            let selected = seconds == current;
            options = options.child(
                row()
                    .id(("interval-option", seconds as usize))
                    .w_full()
                    .px(px(8.))
                    .py(px(6.))
                    .gap(px(10.))
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected))
                    .hover(move |s| s.bg(p.hover))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |atlas, _, w, cx| {
                        atlas.interval_open = false;
                        atlas.command(Cmd::Set(prefs::Change::Interval(seconds)), w, cx);
                        cx.notify();
                    }))
                    .child(text(format!("{seconds} 秒"), 13., p.ink))
                    .when(selected, |d| {
                        d.child(icon("\u{e73e}", 11.).text_color(p.accent))
                    }),
            );
        }
        Popover::new("interval-picker")
            .open(self.interval_open)
            .anchor(Anchor::BottomLeft)
            .offset(px(10.))
            .on_open_change(move |open, _, cx| {
                let open = *open;
                entity.update(cx, |atlas, cx| {
                    if atlas.interval_open != open {
                        atlas.interval_open = open;
                        cx.notify();
                    }
                });
            })
            .trigger(
                Button::new("interval-trigger")
                    .ghost()
                    .compact()
                    .label(format!("实时 · {} 秒", self.interval))
                    .tooltip("选择实时采样间隔"),
            )
            .child(
                column()
                    .w(px(156.))
                    .gap(px(4.))
                    .child(
                        div()
                            .px(px(8.))
                            .pt(px(2.))
                            .child(text("实时采样间隔", 11., p.muted)),
                    )
                    .child(options),
            )
    }
    pub(super) fn footer(&self, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let offline = self.live.is_some();
        let heavy = self.view.files() || self.view.physical();
        let live_interval = !offline && !self.paused && !heavy;
        let at = if self.view.files() {
            self.snap.files.as_ref().map(|s| s.at)
        } else if self.view.physical() {
            self.snap.physical.as_ref().map(|s| s.at)
        } else {
            Some(self.snap.system.timestamp_ms)
        };
        let status = if offline {
            "只读快照".into()
        } else if self.paused {
            "已暂停".into()
        } else if heavy {
            "手动扫描".into()
        } else {
            format!("实时 · {} 秒", self.interval)
        };
        let mut footer = row()
            .gap(px(9.))
            .h(px(40.))
            .w_full()
            .flex_none()
            .child(
                div()
                    .size(px(7.))
                    .rounded(px(4.))
                    .bg(if offline || self.paused || heavy {
                        p.warn
                    } else {
                        p.good
                    }),
            )
            .when(live_interval, |footer| {
                footer.child(self.interval_picker(p, cx))
            })
            .when(!live_interval, |footer| {
                footer.child(text(status, 12., p.muted))
            });
        if let Some(at) = at {
            footer = footer.child(text(local_time(at, offline), 12., p.muted));
        }
        let note = if let Some((job, _)) = &self.job {
            format!("{job}…")
        } else if let Some((message, _)) = &self.message {
            message.clone()
        } else if let Some(e) = &self.error {
            e.clone()
        } else if self.view.physical()
            && let Some(w) = self
                .snap
                .physical
                .as_ref()
                .and_then(|p| p.data.warning.as_ref())
        {
            w.clone()
        } else if let Some(w) = self.snap.system.warnings.first() {
            w.clone()
        } else if let Some(base) = &self.base
            && self.view == View::Processes
        {
            format!("基线   {}", local_time(base.timestamp_ms, offline))
        } else if self.view.files()
            && let Some(f) = &self.snap.files
        {
            format!(
                "已扫描 {} 个进程，跳过 {} 个，部分读取 {} 个",
                f.data.scanned, f.data.skipped, f.data.partial
            )
        } else if self.view == View::Overview {
            format!("共 {} 个进程", self.snap.system.process_count)
        } else {
            format!("{} 条记录", number(self.order.len() as u64))
        };
        footer = footer
            .child(divider(p))
            .child(text(note, 12., p.muted).flex_1().min_w_0().truncate());
        if self.timer.enabled() {
            footer = footer.child(
                self.btn(
                    "count",
                    Clean(true),
                    super::icons::clock(),
                    self.counter(),
                    "管理定时清理",
                    cx,
                )
                .text_color(p.accent),
            );
        }
        footer
            .child(icon("\u{ea18}", 14.).text_color(p.muted))
            .child(text(
                if self.admin {
                    "管理员"
                } else {
                    "标准权限"
                },
                12.,
                p.muted,
            ))
            .child(self.btn("info", Info, "\u{e946}", "", "查看采样详情和快捷键", cx))
    }
    fn subbar(&self, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let mut bar = row().flex_none().gap(px(9.)).pb(px(10.));
        if self.view == View::Pages {
            bar = bar
                .child(self.btn("prev", Batch(-1), "\u{e76b}", "", "上一批", cx))
                .child(text(
                    format!(
                        "{} / {} 批",
                        self.batches().min(self.batch + 1),
                        number(self.batches() as u64)
                    ),
                    13.,
                    p.muted,
                ))
                .child(self.btn("next", Batch(1), "\u{e76c}", "", "下一批", cx))
                .child(spacer())
                .child(
                    div()
                        .w(px(190.))
                        .child(Input::new(&self.address).cleanable(true).h(px(32.))),
                )
                .child(self.btn(
                    "jump",
                    Jump,
                    "\u{e751}",
                    "定位",
                    "按十六进制物理地址定位",
                    cx,
                ));
        } else if let Some(exact) = &self.exact {
            bar = bar
                .child(
                    text(exact.clone(), 13., p.muted)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(self.btn(
                    "reset",
                    ResetFile,
                    "\u{e711}",
                    "显示全部",
                    "清除文件筛选",
                    cx,
                ));
        } else {
            let hint = match self.view {
                View::Ranges => "双击范围，跳转至该段的第一个物理页。",
                View::Files => "双击查看映射明细。≥ 表示已知下限，共享页可能重复计入。",
                View::Details => "≥ 表示驻留查询不完整，未知值留空导出。共享页可能重复计入。",
                View::Priority => {
                    "P0 优先级最低，P7 最高。累计再利用表示从备用列表回收过的内存总量。"
                }
                _ => "按物理页面用途和状态汇总。点击重新扫描可更新物理页数据。",
            };
            bar = bar.child(text(hint, 13., p.muted));
        }
        bar
    }
    fn small_view(&self, short: bool, progress: f32, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let s = &self.snap.system;
        if (self.prefs.studio.slim || short) && self.live.is_none() {
            let used = s.total.saturating_sub(s.available);
            return column()
                .w_full()
                .p(px(16.))
                .gap(px(12.))
                .child(
                    row()
                        .child(bold(
                            format!("{:.0}%", 100. * model::fraction(used, s.total)),
                            26.,
                            p.accent,
                        ))
                        .child(spacer())
                        .child(text(
                            format!("{} / {}", bytes(used), bytes(s.total)),
                            15.,
                            p.ink,
                        )),
                )
                .child(
                    column()
                        .h(px(112.))
                        .w_full()
                        .child(graphs::mini(&self.snap, self.dark, progress)),
                )
                .child(
                    row()
                        .child(text(
                            format!(
                                "可用 {}    ·    {} 个进程",
                                bytes(s.available),
                                s.process_count
                            ),
                            13.,
                            p.muted,
                        ))
                        .child(spacer())
                        .child(self.btn("slim-expand", Mini, "", "展开", "", cx)),
                );
        }
        let mut card = column()
            .p(px(18.))
            .rounded(px(9.))
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .gap(px(13.));
        for (title, val, total, color) in [
            (
                "物理内存",
                s.total.saturating_sub(s.available),
                s.total,
                p.accent,
            ),
            (
                "系统提交",
                s.commit,
                s.commit_limit,
                if self.dark {
                    rgb(0xbaabff)
                } else {
                    rgb(0x7652c2)
                },
            ),
        ] {
            let ratio = model::fraction(val, total);
            card = card
                .child(
                    row()
                        .justify_between()
                        .child(bold(title, 15., p.ink))
                        .child(text(
                            format!(
                                "{}  /  {}     {:.1}%",
                                bytes(val),
                                bytes(total),
                                ratio * 100.
                            ),
                            13.,
                            p.ink,
                        )),
                )
                .child(
                    div()
                        .rounded(px(4.))
                        .h(px(6.))
                        .w_full()
                        .bg(p.border)
                        .child(div().w(relative(ratio)).h_full().rounded(px(4.)).bg(color)),
                );
        }
        card = card.child(
            row()
                .justify_between()
                .pt(px(4.))
                .child(text(format!("可用   {}", bytes(s.available)), 13., p.muted))
                .child(text(format!("进程   {}", s.process_count), 13., p.muted)),
        );
        let mut buttons = row().gap(px(5.)).justify_between();
        if self.live.is_none() {
            buttons = buttons
                .child(self.btn(
                    "timer-sm",
                    Clean(true),
                    super::icons::clock(),
                    self.counter(),
                    "",
                    cx,
                ))
                .child(self.btn("clean-sm", Clean(false), "\u{ea99}", "内存清理", "", cx));
        } else {
            buttons = buttons.child(self.btn("live-sm", Live, "\u{e72b}", "返回实时", "", cx));
        }
        column()
            .flex_1()
            .p(px(16.))
            .gap(px(14.))
            .child(
                row()
                    .justify_between()
                    .child(bold(
                        if self.live.is_some() {
                            "只读快照"
                        } else if self.paused {
                            "已暂停"
                        } else {
                            "内存概览"
                        },
                        19.,
                        p.ink,
                    ))
                    .child(self.btn("mini-settings", Settings, "\u{e713}", "", "设置", cx)),
            )
            .child(card)
            .child(graphs::mini(&self.snap, self.dark, progress))
            .child(buttons)
            .child(
                text(
                    self.job.as_ref().map_or_else(
                        || {
                            self.message.as_ref().map_or_else(
                                || {
                                    format!(
                                        "物理内存趋势    ·    {}",
                                        local_time(s.timestamp_ms, false)
                                    )
                                },
                                |(m, _)| m.clone(),
                            )
                        },
                        |(m, _)| m.to_string(),
                    ),
                    12.,
                    p.muted,
                )
                .truncate(),
            )
    }
    fn keys(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if self.studio.popup.take().is_some() {
            cx.notify();
            if key == "escape" {
                cx.stop_propagation();
                return;
            }
        }
        if key == "escape" && self.studio.history && !self.settings_open && self.panel.is_none() {
            self.studio.history = false;
            self.studio.time.clear();
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.picker.active() {
            if key == "escape" {
                self.cancel_pick(w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.panel.is_some() {
            if key == "escape" {
                if self.panel == Some(Panel::Font) && !self.font_query.is_empty() {
                    self.font_query.clear();
                    self.font_search.update(cx, |s, cx| s.set_value("", w, cx));
                } else {
                    self.command(Close, w, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        if self.settings_open {
            match (e.keystroke.modifiers.control, key) {
                (true, "f") => {
                    self.settings_search.update(cx, |s, cx| s.focus(w, cx));
                    cx.stop_propagation();
                }
                (_, "escape") => {
                    if self.settings_query.is_empty() {
                        self.command(Close, w, cx);
                    } else {
                        self.command(ClearSettingsSearch, w, cx);
                    }
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }
        let shortcut = match (e.keystroke.modifiers.control, key) {
            (_, "escape") if self.details && self.selection.is_some() => CloseDetails,
            (_, "f5") => Refresh,
            (true, "s") => Save,
            (true, "o") => Open,
            (true, "d") => Compare,
            (true, "e") => Export,
            (true, "f") if !compact(w.viewport_size()) && self.view != View::Overview => {
                self.search.update(cx, |s, cx| s.focus(w, cx));
                cx.stop_propagation();
                return;
            }
            (true, "c")
                if self.focus.is_focused(w)
                    && let Some(id) = self.selection =>
            {
                self.copy_row(id, cx);
                cx.notify();
                return;
            }
            _ => return,
        };
        self.command(shortcut, w, cx);
        cx.stop_propagation();
    }
}
impl Render for Atlas {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.table_dirty && !self.hidden && tray::shown(w) {
            self.rebuild();
        }
        let p = colors(self.dark);
        let s = w.viewport_size();
        let mini = compact(s);
        let visible = self.headless || (!self.hidden && tray::shown(w));
        motion::set_speed(if visible && !cx.reduce_motion() {
            self.prefs.studio.speed
        } else {
            3
        });
        let alpha = if mini && !self.settings_open && self.panel.is_none() {
            self.prefs.studio.alpha
        } else {
            100
        };
        if !self.headless && self.studio.alpha != alpha {
            if (self.studio.alpha != 0 || alpha != 100) && !tray::mini_alpha(w, alpha) {
                self.note("当前窗口不支持透明度");
            }
            self.studio.alpha = alpha;
        }
        self.studio.progress = self
            .studio
            .flash
            .map_or(1., |t| motion::phase(t, 340., w, cx));
        if self.studio.progress >= 1. {
            self.studio.flash = None;
            self.studio.moves.clear();
        }
        let closing = self
            .studio
            .close
            .map_or(0., |t| motion::phase(t, 170., w, cx));
        if closing >= 1. {
            self.details = false;
            self.studio.close = None;
        }
        let target = if self.collapsed || s.width < px(1040.) {
            60.
        } else {
            186.
        };
        let nav_w = if s.width < px(1040.) {
            60.
        } else {
            self.sidebar_motion
                .as_ref()
                .map_or(target, |a| a.width(target, w, cx))
        };
        if nav_w == target {
            self.sidebar_motion = None;
        }
        let progress = if !self.settings_open
            && !self.hidden
            && !self.paused
            && self.live.is_none()
            && (mini
                || self.view == View::Overview
                || self.view == View::Processes
                    && (self.prefs.ribbon == RibbonMode::Always
                        || self.prefs.ribbon == RibbonMode::Auto
                            && s.height >= px(500.)
                            && s.width >= px(862.)))
        {
            self.chart_start
                .map_or(1., |start| motion::phase(start, 280., w, cx))
        } else {
            1.
        };
        if progress >= 1. {
            self.chart_start = None;
        }
        let font = prefs::resolve_font(&self.prefs, &self.fonts).to_string();
        let mut root = column()
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::keys))
            .when(self.studio.drag.is_some(), |d| {
                d.on_mouse_move(cx.listener(|a, e: &MouseMoveEvent, _, cx| {
                    if e.pressed_button == Some(MouseButton::Left) {
                        a.resize_control(e.position.x.into(), cx);
                    } else {
                        a.studio.drag = None;
                        a.save_prefs(cx);
                        cx.notify();
                    }
                }))
                .capture_any_mouse_up(cx.listener(
                    |a, e: &MouseUpEvent, _, cx| {
                        if e.button == MouseButton::Left {
                            a.studio.drag = None;
                            a.save_prefs(cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    },
                ))
            })
            .when(self.settings_open && self.panel.is_none(), |root| {
                root.on_mouse_move(cx.listener(|a, e: &MouseMoveEvent, w, cx| {
                    if a.picker.active() {
                        if e.pressed_button == Some(MouseButton::Left) {
                            a.preview_pick(e.position, w, cx);
                        } else {
                            a.cancel_pick(w, cx);
                        }
                    }
                }))
                .capture_any_mouse_up(cx.listener(|a, e: &MouseUpEvent, w, cx| {
                    if e.button == MouseButton::Left && a.picker.active() {
                        a.finish_pick(e.position, w, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|a, e: &MouseUpEvent, w, cx| {
                        a.finish_pick(e.position, w, cx);
                    }),
                )
            })
            .on_drop(cx.listener(|a, paths: &ExternalPaths, _, cx| {
                if a.panel.is_none()
                    && !a.settings_open
                    && let Some(p) = paths.paths().first()
                {
                    if paths.paths().len() > 1 {
                        a.compare_files(Some(paths.paths().to_vec()));
                    } else {
                        a.open(Some(p.clone()));
                    }
                    cx.notify();
                }
            }))
            .font_family(font)
            .text_size(model::font_px(14.))
            .text_color(p.ink)
            .bg(Rgba { a: 0.91, ..p.body })
            .child(self.titlebar(mini, s, cx));
        if self.settings_open {
            if mini {
                root = root.child(self.settings_page(s, true, cx));
            } else {
                let nav = div()
                    .overflow_y_scrollbar()
                    .id("nav-scroll")
                    .w(px(nav_w))
                    .h_full()
                    .flex_none()
                    .child(
                        self.sidebar(nav_w, cx)
                            .h((s.height - px(53.)).max(px(509.))),
                    );
                root = root.child(
                    row()
                        .min_h_0()
                        .w_full()
                        .flex_1()
                        .child(nav)
                        .child(self.settings_page(s, false, cx)),
                );
            }
        } else if mini {
            root = root.child(self.small_view(s.height < px(424.), progress, cx));
        } else {
            let frame = column()
                .flex_1()
                .h_full()
                .px(px(18.))
                .rounded_tl(px(10.))
                .bg(if self.dark {
                    rgb(0x232323)
                } else {
                    rgb(0xf9f9f9)
                })
                .border_l_1()
                .border_t_1()
                .border_color(p.border)
                .child(self.toolbar(s.width >= px(1100.), cx));
            let mut content = column().flex_1().min_h_0().w_full();
            if self.studio.history && self.live.is_none() {
                content = content.child(
                    div()
                        .id("timeline-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(self.timeline(cx)),
                );
            } else if self.view == View::Overview {
                content = content.child(
                    div()
                        .overflow_scrollbar()
                        .id("overview-scroll")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(
                            graphs::overview(
                                &self.snap,
                                self.dark,
                                progress,
                                self.live.is_none().then_some(&self.recent),
                                cx,
                            )
                            .w((s.width - px(nav_w + 37.)).max(px(780.)))
                            .h((s.height - px(151.)).max(px(480.))),
                        ),
                );
            } else {
                if self.view == View::Processes {
                    let show_ribbon = match self.prefs.ribbon {
                        RibbonMode::Always => true,
                        RibbonMode::Hidden => false,
                        RibbonMode::Auto => s.height >= px(500.) && s.width >= px(862.),
                    };
                    if show_ribbon {
                        content = content
                            .child(graphs::ribbon(&self.snap, self.dark, progress))
                            .child(div().h(px(12.)).flex_none());
                    } else if self.prefs.ribbon == RibbonMode::Auto {
                        let sys = &self.snap.system;
                        content = content.child(
                            text(
                                format!(
                                    "已用   {}    /    {}         可用   {}         进程   {}",
                                    bytes(sys.total.saturating_sub(sys.available)),
                                    bytes(sys.total),
                                    bytes(sys.available),
                                    sys.process_count
                                ),
                                13.,
                                p.muted,
                            )
                            .pb(px(12.)),
                        );
                    }
                    if self.base.is_some() {
                        content = content.child(self.comparison_bar(s.width, cx));
                    }
                } else {
                    content = content.child(self.subbar(cx));
                }
                let missing = self.live.is_some()
                    && ((self.view.files() && self.snap.files.is_none())
                        || (self.view.physical() && self.snap.physical.is_none()));
                if missing {
                    content = content.child(row().flex_1().justify_center().child(text(
                        "这份快照未包含此类扫描数据",
                        15.,
                        p.muted,
                    )));
                } else {
                    let mut table = row()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_stretch()
                        .child(self.grid(cx));
                    if self.view == View::Processes
                        && self.details
                        && let Some(id) = self.selection
                        && let Some(panel) = self.process_details(id, cx)
                    {
                        table = table.child(panel.with_animation(
                            "detail-slide",
                            motion::enter_animation(),
                            move |d, t| {
                                let t = t * (1. - closing);
                                d.relative().left(px(26. * (1. - t))).opacity(t)
                            },
                        ));
                    }
                    content = content.child(table);
                }
            }
            root = root.child(
                row()
                    .min_h_0()
                    .w_full()
                    .flex_1()
                    .child(
                        div()
                            .overflow_y_scrollbar()
                            .id("nav-scroll")
                            .w(px(nav_w))
                            .h_full()
                            .flex_none()
                            .child(
                                self.sidebar(nav_w, cx)
                                    .h((s.height - px(53.)).max(px(509.))),
                            ),
                    )
                    .child(
                        frame
                            .child(motion::page(
                                (
                                    "main-content-enter",
                                    self.view as usize * 2 + usize::from(self.live.is_some()),
                                ),
                                content,
                            ))
                            .child(self.footer(cx)),
                    ),
            );
        }
        if let Some(panel) = self.panel {
            root = root.child(self.dialog(panel, s, cx));
        }
        if let Some((pos, key, name)) = &self.studio.popup
            && !self.settings_open
            && self.panel.is_none()
        {
            root = root.child(self.context(*pos, *key, name, s, cx));
        }
        if let Some(reveal) = &self.reveal {
            let t = motion::phase(reveal.start, 360., w, cx);
            if t < 1. {
                root = root.child(reveal.layer(s, t, self.dark));
            } else {
                self.reveal = None;
            }
        }
        root
    }
}
