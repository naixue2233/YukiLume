use super::*;
use Cmd::*;
use shell::{bold, colors, column, icon, row, spacer, text};

impl Atlas {
    fn clean_body(&self, mini: bool, dialog_width: Pixels, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let choice_width = (dialog_width - px(46.)).max(px(200.));
        let options = [
            ("手动清理", !self.scheduled, Clean(false)),
            ("定时清理", self.scheduled, Clean(true)),
        ];
        let mut body = column()
            .gap(px(13.))
            .flex_none()
            .child(self.setting_choices(p, "clean-mode", &options, choice_width, cx));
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
            "重启后自动恢复。首次清理等待一个完整间隔，错过的任务不会补跑。"
        } else {
            "清理会影响全系统。备用内存已经计入可用内存，通常无需清空。"
        };
        body = body.child(
            div()
                .text_size(model::font_px(13.))
                .line_height(model::font_px(20.))
                .text_color(p.muted)
                .child(desc),
        );
        if !self.admin {
            body = body.child(
                div()
                    .text_size(model::font_px(13.))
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
                "每隔 {} 分钟清理一次。重启程序后自动恢复。手动停止、打开快照或清理失败时关闭。{}",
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
        let mut body = column().gap(px(12.)).flex_none().child(
            div()
                .text_color(p.warn)
                .line_height(model::font_px(22.))
                .child(msg),
        );
        for (i, action) in CleanOp::ALL.iter().enumerate() {
            if self.choices[i] {
                body = body.child(
                    column()
                        .gap(px(5.))
                        .flex_none()
                        .child(bold(action.label(), 14., p.ink))
                        .child(
                            div()
                                .line_height(model::font_px(21.))
                                .text_size(model::font_px(13.))
                                .text_color(p.muted)
                                .child(action.warning()),
                        ),
                );
            }
        }
        body
    }
    fn font_body(&self, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let query = self.font_query.trim();
        let missing = prefs::font_missing(&self.prefs, &self.fonts);
        let mut rows = column().gap(px(3.)).flex_none();
        let mut shown = 0;
        for (i, name) in self.fonts.iter().enumerate() {
            let default = i == 0;
            let label = if default {
                format!("默认（{name}）")
            } else {
                name.clone()
            };
            let haystack = if default {
                format!("默认 default {name}")
            } else {
                name.clone()
            };
            if !prefs::matches(query, &haystack) {
                continue;
            }
            shown += 1;
            let selected = if default {
                self.prefs.font.is_none() || missing
            } else {
                self.prefs.font.as_deref() == Some(name.as_str())
            };
            let mut row = row()
                .id(("font-row", i))
                .h(px(35.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .when(selected, |d| d.bg(p.selected))
                .on_mouse_down(MouseButton::Left, |_, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |a, _, w, cx| {
                    a.command(Cmd::Set(prefs::Change::Font(i)), w, cx)
                }));
            row = if default {
                row.child(text(label, 13.5, if selected { p.accent } else { p.ink }))
            } else {
                row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(name.clone())
                        .text_size(model::font_px(13.5))
                        .text_color(if selected { p.accent } else { p.ink })
                        .child(label),
                )
            };
            if selected {
                row = row
                    .child(spacer())
                    .child(icon("\u{e73e}", 12.).text_color(p.accent));
            }
            rows = rows.child(row);
        }
        if shown == 0 {
            rows = rows.child(text("没有找到匹配的字体", 13., p.muted).p(px(10.)));
        }
        column()
            .gap(px(10.))
            .flex_none()
            .child(
                Input::new(&self.font_search)
                    .cleanable(true)
                    .prefix(icon("\u{e721}", 15.).text_color(p.muted))
                    .h(px(34.)),
            )
            .child(rows)
    }
    fn close_body(&self, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let checked = self.close_remember;
        let checkbox = row()
            .id("close-remember")
            .gap(px(9.))
            .py(px(4.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|a, _, w, cx| a.command(ToggleCloseRemember, w, cx)))
            .child(
                div()
                    .size(px(19.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if checked { p.accent } else { p.border })
                    .when(checked, |d| {
                        d.bg(p.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("\u{e73e}", 12.).text_color(p.on_accent))
                    }),
            )
            .child(text("记住我的选择，下次不再询问", 13.5, p.ink));
        column()
            .gap(px(9.))
            .flex_none()
            .child(
                div()
                    .text_size(model::font_px(13.5))
                    .line_height(model::font_px(21.))
                    .text_color(p.ink)
                    .child("关闭窗口后要收起到托盘，还是直接退出？"),
            )
            .child(
                div()
                    .text_size(model::font_px(12.5))
                    .line_height(model::font_px(19.))
                    .text_color(p.muted)
                    .child("收起到托盘：继续在通知区域运行，采样与定时清理不中断。"),
            )
            .child(
                div()
                    .text_size(model::font_px(12.5))
                    .line_height(model::font_px(19.))
                    .text_color(p.muted)
                    .child("直接退出后暂停清理，下次启动自动恢复。"),
            )
            .child(
                div()
                    .text_size(model::font_px(12.))
                    .line_height(model::font_px(18.))
                    .text_color(p.muted)
                    .child("勾选后，下次关闭会直接执行本次选择，不再弹出此提示；可在「设置 → 启动与后台 → 关闭窗口时」改回「每次询问」。"),
            )
            .child(checkbox)
    }
    fn update_body(&self, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let update::Status::Available(info) = &self.updater.status else {
            return div();
        };
        let mut body = column().gap(px(12.)).flex_none()
            .child(div().text_color(p.accent).text_size(model::font_px(15.))
                .child(format!("YukiLume {}  →  {}", update::CURRENT, info.tag)))
            .child(div().text_color(p.muted).text_size(model::font_px(12.5))
                .child(format!("发布时间（本地）  {}", info.published)))
            .child(div().bg(p.body).rounded(px(8.)).p(px(14.)).text_color(p.ink)
                .text_size(model::font_px(13.5)).line_height(model::font_px(22.))
                .child(info.notes.clone()))
            .child(div().text_color(p.muted).text_size(model::font_px(12.5))
                .line_height(model::font_px(19.))
                .child("立即更新会打开 GitHub 发布页，供你下载安装包或便携版。选择稍后再说，24 小时内不再提醒此版本。"));
        if self.updater.browser_failed {
            body = body.child(
                row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(text("无法打开浏览器", 12., p.warn))
                    .child(self.btn("copy-update", CopyRelease, "", "复制发布页链接", "", cx)),
            );
        }
        body
    }

    fn thread_alert_body(&self) -> Div {
        let p = colors(self.dark);
        let line = |value: String, color| {
            div()
                .min_w_0()
                .text_size(model::font_px(13.))
                .line_height(model::font_px(20.))
                .text_color(color)
                .child(value)
        };
        let Some(alerts) = self.thread_watch.alerts(Instant::now()) else {
            return line("暂时无法确认窗口响应状态，检测稍后会重试。".into(), p.warn);
        };
        if alerts.is_empty() {
            return row()
                .gap(px(8.))
                .child(icon("\u{e73e}", 15.).text_color(p.good))
                .child(line("相关窗口已恢复响应或关闭。".into(), p.ink));
        }
        let mut body = column().flex_none().gap(px(10.)).child(line(
            format!(
                "Windows 检测到 {} 个窗口线程未及时处理消息。它们可能正在等待资源或执行耗时任务。",
                alerts.len()
            ),
            p.muted,
        ));
        for alert in alerts {
            let mut details = column()
                .gap(px(6.))
                .flex_none()
                .w_full()
                .bg(p.body)
                .rounded(px(6.))
                .p(px(12.))
                .child(
                    row()
                        .gap(px(12.))
                        .child(
                            bold(
                                alert
                                    .process_name
                                    .clone()
                                    .unwrap_or_else(|| "进程名称不可用".into()),
                                14.,
                                p.ink,
                            )
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                        )
                        .child(
                            text(format!("PID {}", alert.process_id), 12.5, p.muted).flex_none(),
                        ),
                )
                .child(
                    row()
                        .gap(px(12.))
                        .child(
                            bold(format!("线程 ID  {}", alert.thread_id), 13., p.warn).flex_none(),
                        )
                        .when_some(alert.thread_name.as_ref(), |d, name| {
                            d.child(text(name.clone(), 13., p.ink).min_w_0().truncate())
                        }),
                );
            if !alert.window_title.is_empty() {
                details = details
                    .child(line(format!("窗口  {}", alert.window_title), p.muted).truncate());
            }
            body = body.child(details);
        }
        body
    }

    pub(super) fn dialog(&self, panel: Panel, s: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let dialog_width = (s.width - px(36.)).min(px(510.));
        let (title, body) = match panel {
            Panel::Clean => (
                "内存清理",
                self.clean_body(s.width < px(570.), dialog_width, cx),
            ),
            Panel::Font => ("界面字体", self.font_body(cx)),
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
                        .text_size(model::font_px(14.))
                        .line_height(model::font_px(24.))
                        .child(self.report.clone()),
                ),
            ),
            Panel::Update => ("发现新版本", self.update_body(cx)),
            Panel::ThreadAlert => ("窗口线程状态", self.thread_alert_body()),
            Panel::Close => ("关闭 YukiLume", self.close_body(cx)),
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
        if panel == Panel::Update {
            footer = footer
                .child(
                    self.btn("update-later", Close, "", "稍后再说", "Esc", cx)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.card)
                        .w(px(108.)),
                )
                .child(
                    self.btn(
                        "update-now",
                        UpdateNow,
                        "",
                        "立即更新",
                        "打开 GitHub 发布页",
                        cx,
                    )
                    .w(px(108.)),
                );
        } else if panel == Panel::Close {
            footer = footer
                .child(
                    self.btn("close-cancel", Close, "", "取消", "取消关闭  Esc", cx)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.card)
                        .w(px(84.)),
                )
                .child(
                    self.btn("close-exit", CloseExit, "", "直接退出", "", cx)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.card)
                        .w(px(104.)),
                )
                .child(
                    self.btn("close-hide", CloseHide, "", "收起到托盘", "", cx)
                        .w(px(116.)),
                );
        } else {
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
        }
        let dialog = column()
            .bg(p.card)
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .shadow_lg()
            .w(dialog_width)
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
            .child(motion::enter(("dialog-enter", panel as usize), dialog))
    }
}
