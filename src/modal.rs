use super::*;
use Cmd::*;
use shell::{bold, colors, column, icon, row, spacer, text};

impl Atlas {
    fn segment(
        &self,
        id: &'static str,
        label: &'static str,
        selected: bool,
        cmd: Cmd,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = colors(self.dark);
        self.btn(id, cmd, "", label, "", cx)
            .flex_1()
            .px(px(4.))
            .relative()
            .when(selected, |d| {
                d.bg(p.card).shadow_xs().child(
                    div()
                        .absolute()
                        .bottom_0()
                        .h(px(3.))
                        .w(px(16.))
                        .rounded(px(2.))
                        .bg(p.accent),
                )
            })
    }
    fn clean_body(&self, mini: bool, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let mut body = column().gap(px(13.)).flex_none().child(
            row()
                .rounded(px(6.))
                .p(px(3.))
                .bg(p.body)
                .child(self.segment("immediate", "手动清理", !self.scheduled, Clean(false), cx))
                .child(self.segment("timed", "定时清理", self.scheduled, Clean(true), cx)),
        );
        if self.scheduled {
            let mut times = row()
                .gap(px(7.))
                .child(text("每隔", 13., p.muted))
                .child(div().w(px(80.)).child(Input::new(&self.minutes).h(px(34.))))
                .child(text("分钟", 13., p.muted))
                .child(spacer());
            if !mini {
                for (id, name, n) in [
                    ("five", "5", 5),
                    ("quarter", "15", 15),
                    ("half", "30", 30),
                    ("hour", "60", 60),
                ] {
                    times = times.child(
                        self.btn(id, Minutes(n), "", name, "设置分钟数", cx)
                            .border_1()
                            .border_color(p.border)
                            .when(self.period == n, |d| d.text_color(p.accent).bg(p.body)),
                    );
                }
            }
            body = body.child(times);
            if !(1..=1440).contains(&self.period) {
                body = body.child(text("请输入 1 至 1440 之间的整数。", 13., p.warn));
            }
        }
        let mut items = column()
            .rounded(px(7.))
            .overflow_hidden()
            .border_1()
            .border_color(p.border)
            .flex_none();
        for (i, action) in CleanOp::ALL.iter().enumerate() {
            let selected = self.choices[i];
            let glyph = row()
                .justify_center()
                .size(px(19.))
                .rounded(px(4.))
                .border_1()
                .when(selected, |d| {
                    d.bg(p.accent)
                        .border_color(p.accent)
                        .text_color(p.on_accent)
                        .child(icon("\u{e73e}", 12.))
                })
                .when(!selected, |d| d.border_color(p.muted));
            let detail = [
                "可能使应用短暂卡顿",
                "可能增加磁盘写入",
                "影响全部缓存优先级",
                "只清除最低优先级",
            ][i];
            items = items.child(
                row()
                    .id(("option", i))
                    .h(px(46.))
                    .flex_none()
                    .gap(px(11.))
                    .px(px(14.))
                    .when(i > 0, |d| d.border_t_1().border_color(p.border))
                    .child(glyph)
                    .child(text(action.label(), 13.5, p.ink))
                    .child(spacer())
                    .when(!mini, |d| d.child(text(detail, 12., p.muted)))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.hover))
                    .on_click(cx.listener(move |s, _, w, cx| s.command(Toggle(i), w, cx))),
            );
        }
        body = body.child(items);
        if self.timer.enabled() {
            body = body.child(
                row()
                    .gap(px(5.))
                    .child(text(
                        format!("每 {} 分钟清理一次", self.timer.minutes),
                        13.,
                        p.accent,
                    ))
                    .child(spacer())
                    .child(
                        self.btn("stop", Stop, "\u{e71a}", "停止定时", "", cx)
                            .text_color(p.warn),
                    ),
            );
        }
        if !self.timer.log.is_empty() {
            body = body.child(row().child(self.btn(
                "log",
                LastReport,
                "\u{e81c}",
                "上次定时结果",
                "",
                cx,
            )));
        }
        let desc = if self.job.is_some() {
            "请等待当前任务结束后再操作。"
        } else if self.scheduled {
            "仅在程序运行时生效。首次清理会等待一个完整间隔，暂停采样不会暂停定时清理。"
        } else {
            "清理会影响全系统。备用内存已经计入可用内存，通常无需清空。"
        };
        body = body.child(
            div()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(p.muted)
                .child(desc),
        );
        if !self.admin {
            body = body.child(
                div()
                    .text_size(px(13.))
                    .text_color(p.warn)
                    .child("当前为标准权限，Windows 可能拒绝清理。"),
            );
        }
        body
    }
    fn confirm_body(&self) -> Div {
        let p = colors(self.dark);
        let msg = if self.scheduled {
            format!(
                "将每隔 {} 分钟执行一次，直到手动停止、打开快照、发生错误或退出程序。{}",
                self.period,
                if self.timer.enabled() {
                    "确认后将替换原定时任务。"
                } else {
                    ""
                }
            )
        } else {
            "确认后立即对本机执行一次。".into()
        };
        let mut body = column()
            .gap(px(12.))
            .flex_none()
            .child(div().text_color(p.warn).line_height(px(22.)).child(msg));
        for (i, action) in CleanOp::ALL.iter().enumerate() {
            if self.choices[i] {
                body = body.child(
                    column()
                        .gap(px(5.))
                        .flex_none()
                        .child(bold(action.label(), 14., p.ink))
                        .child(
                            div()
                                .line_height(px(21.))
                                .text_size(px(13.))
                                .text_color(p.muted)
                                .child(action.warning()),
                        ),
                );
            }
        }
        body
    }
    fn settings_body(&self, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let mut intervals = row().rounded(px(6.)).p(px(3.)).bg(p.body);
        for (id, name, n) in [
            ("1s", "1 秒", 1),
            ("2s", "2 秒", 2),
            ("5s", "5 秒", 5),
            ("10s", "10 秒", 10),
            ("30s", "30 秒", 30),
        ] {
            intervals =
                intervals.child(self.segment(id, name, self.interval == n, Interval(n), cx));
        }
        column().gap(px(13.)).flex_none()
            .child(bold("实时采样间隔",14.,p.ink)).child(intervals)
            .child(div().line_height(px(20.)).text_size(px(13.)).text_color(p.muted).child("物理页和文件映射仅在首次进入或手动刷新时扫描。快照会包含最近一次扫描的结果。"))
            .child(row().justify_between().child(bold("外观",14.,p.ink))
               .child(self.btn("toggle",Theme,if self.dark{"\u{e706}"}else{"\u{e708}"},if self.dark{"切换为浅色"}else{"切换为深色"},"",cx)))
            .child(row().justify_between().child(bold("通知区域",14.,p.ink))
                .when(self.tray.is_some(),|d|d.child(self.btn("hide",Tray,"\u{e896}","隐藏到托盘","",cx)))
                .when(self.tray.is_none(),|d|d.child(text("未启用",13.,p.muted))))
            .child(div().h(px(1.)).bg(p.border))
            .child(text("RAM Atlas   0.3.0    ·    Rust  /  GPUI Kit",13.,p.muted))
    }
    pub(super) fn dialog(&self, panel: Panel, s: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let (title, body) = match panel {
            Panel::Clean => ("内存清理", self.clean_body(s.width < px(570.), cx)),
            Panel::Settings => ("设置", self.settings_body(cx)),
            Panel::Confirm => (
                if self.scheduled {
                    "确认定时清理"
                } else {
                    "确认立即清理"
                },
                self.confirm_body(),
            ),
            Panel::Report => (
                "详细信息",
                column().flex_none().child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(24.))
                        .child(self.report.clone()),
                ),
            ),
        };
        let mut footer = row()
            .w_full()
            .p(px(16.))
            .gap(px(10.))
            .bg(p.body)
            .border_t_1()
            .border_color(p.border)
            .flex_none()
            .justify_end();
        if matches!(panel, Panel::Clean | Panel::Confirm) {
            let (cmd, label) = if panel == Panel::Clean {
                (Review, "下一步")
            } else if self.scheduled {
                (Run, "启用定时清理")
            } else {
                (Run, "立即清理")
            };
            footer = footer.child(self.btn("review", cmd, "", label, "", cx).w(px(132.)));
        }
        let cancel = match panel {
            Panel::Confirm => "返回",
            Panel::Clean => "取消",
            _ => "关闭",
        };
        footer = footer.child(
            self.btn("cancel", Close, "", cancel, "", cx)
                .border_1()
                .border_color(p.border)
                .bg(p.card)
                .w(px(116.)),
        );
        let dialog = column()
            .bg(p.card)
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .shadow_lg()
            .w((s.width - px(36.)).min(px(510.)))
            .child(
                row()
                    .pt(px(19.))
                    .pb(px(15.))
                    .px(px(23.))
                    .flex_none()
                    .child(bold(title, 20., p.ink)),
            )
            .child(
                div()
                    .overflow_y_scrollbar()
                    .id(("dialog-scroll", panel as usize))
                    .h_auto()
                    .max_h(s.height - px(184.))
                    .px(px(23.))
                    .pb(px(20.))
                    .child(body),
            )
            .child(footer);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000062))
            .child(dialog)
    }
}
