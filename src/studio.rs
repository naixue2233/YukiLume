use super::*;
use crate::shell::{bold, colors, column, row, spacer, text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const COLS: [&str; 15] = [
    "进程名",
    "PID",
    "工作集",
    "私有工作集",
    "私有提交",
    "工作集峰值",
    "缺页次数",
    "线程",
    "句柄",
    "会话",
    "工作集变化",
    "状态",
    "私有提交变化",
    "私有工作集变化",
    "基线工作集",
];
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub threshold: u8,
    pub hold: u16,
    pub capture: bool,
    pub watches: BTreeMap<String, u32>,
    pub nav: Vec<View>,
    pub hidden: Vec<View>,
    pub columns: Vec<String>,
    pub widths: BTreeMap<String, u16>,
    pub freeze: bool,
    pub detail: u16,
    pub speed: u8,
    pub radius: u8,
    pub density: u8,
    pub dots: bool,
    pub alpha: u8,
    pub slim: bool,
    pub snap: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            threshold: 0,
            hold: 30,
            capture: false,
            watches: Default::default(),
            nav: View::ALL.to_vec(),
            hidden: vec![],
            columns: vec![],
            widths: Default::default(),
            freeze: true,
            detail: 298,
            speed: 1,
            radius: 9,
            density: 1,
            dots: true,
            alpha: 100,
            slim: false,
            snap: false,
        }
    }
}
impl Options {
    pub fn sanitize(&mut self) {
        self.threshold = self.threshold.min(100);
        self.hold = self.hold.clamp(5, 600);
        let mut nav = vec![];
        for &v in self.nav.iter().chain(View::ALL.iter()) {
            if !nav.contains(&v) {
                nav.push(v);
            }
        }
        self.nav = nav;
        self.hidden.retain(|v| *v != View::Processes);
        self.hidden.sort_by_key(|v| *v as usize);
        self.hidden.dedup();
        self.columns.retain(|s| COLS[1..].contains(&s.as_str()));
        self.columns.sort();
        self.columns.dedup();
        self.widths
            .retain(|n, w| COLS.contains(&n.as_str()) && (54..=520).contains(w));
        self.detail = self.detail.clamp(256, 500);
        self.speed = self.speed.min(3);
        self.density = self.density.min(2);
        self.radius = self.radius.min(20);
        self.alpha = self.alpha.clamp(55, 100);
        self.watches = std::mem::take(&mut self.watches)
            .into_iter()
            .filter(|(k, _)| !k.is_empty() && k.len() < 1024)
            .take(64)
            .map(|(k, v)| (k.to_lowercase(), v))
            .collect();
    }
    pub fn views(&self) -> Vec<View> {
        self.nav
            .iter()
            .copied()
            .filter(|v| !self.hidden.contains(v))
            .collect()
    }
    pub fn height(&self) -> f32 {
        [29., 35., 42.][self.density as usize]
    }
}
#[derive(Clone, Copy, PartialEq)]
pub enum Edit {
    History,
    WatchOnly,
    Watch,
    Limit(u32),
    Remove(usize),
    CopyPid,
    Folder,
    Properties,
    Copy,
    Threshold(u8),
    Hold(u16),
    Capture,
    Alerts,
    Speed(u8),
    Radius(u8),
    Density(u8),
    Dots(bool),
    Alpha(u8),
    Slim,
    Snap,
    Hide(View),
    Up(usize),
    Column(usize),
    Freeze,
    ResetGrid,
    ResetNav,
    Range(usize),
    Play,
    Next(i32),
    Compare,
    Track(usize),
    TrackAll,
    Detail,
}
#[derive(Clone, Copy)]
pub enum Drag {
    Column(&'static str, f32, f32),
    Pane(f32, f32),
}
#[derive(Default)]
pub struct Studio {
    pub progress: f32,
    pub history: bool,
    pub only: bool,
    pub popup: Option<(Point<Pixels>, monitor::Key, String)>,
    pub drag: Option<Drag>,
    pub close: Option<Instant>,
    pub flash: Option<Instant>,
    pub moves: HashMap<monitor::Key, (isize, i8)>,
    pub time: timeline::State,
    pub alpha: u8,
    pub last_bounds: Option<(Instant, bool)>,
}
fn toggle<T: PartialEq>(values: &mut Vec<T>, v: T) {
    if let Some(i) = values.iter().position(|x| *x == v) {
        values.remove(i);
    } else {
        values.push(v)
    }
}
impl Atlas {
    pub fn edit_studio(&mut self, edit: Edit, w: &mut Window, cx: &mut Context<Self>) {
        use Edit::*;
        let target = self
            .studio
            .popup
            .take()
            .map(|(_, k, n)| (k, n))
            .or_else(|| {
                let id = self.selection?;
                Some((
                    self.data.processes.get(id)?.key,
                    self.data.rows.get(id)?[0].raw(),
                ))
            });
        let o = &mut self.prefs.studio;
        match edit {
            History => {
                self.studio.history = !self.studio.history;
                self.studio.time.clear();
                cx.notify();
                return;
            }
            WatchOnly => {
                self.studio.only = !self.studio.only;
                self.reorder();
                cx.notify();
                return;
            }
            Detail | Watch | Limit(_) | CopyPid | Folder | Properties | Copy => {
                let Some((key, name)) = target else { return };
                let id = self.data.processes.iter().position(|p| p.key == key);
                let name = name.to_lowercase();
                match edit {
                    CopyPid => {
                        cx.write_to_clipboard(ClipboardItem::new_string(key.0.to_string()));
                        self.note("已复制 PID");
                        return;
                    }
                    Copy => {
                        if let Some(id) = id {
                            self.copy_row(id, cx)
                        }
                        return;
                    }
                    Folder | Properties => {
                        if self.live.is_none() && !self.headless {
                            if let Err(e) =
                                crate::native_icons::file_action(key, edit == Properties)
                            {
                                self.note(e);
                            }
                        }
                        return;
                    }
                    Detail => {
                        if let Some(id) = id {
                            self.select_row(id, false, w, cx);
                        }
                        return;
                    }
                    _ => {
                        if edit == Watch && o.watches.remove(&name).is_some() {
                        } else if o.watches.len() >= 64 && !o.watches.contains_key(&name) {
                            self.note("最多可关注 64 个程序");
                            return;
                        } else {
                            o.watches
                                .insert(name, if let Limit(v) = edit { v } else { 0 });
                        }
                        self.monitor.reset_alerts();
                        self.reorder();
                    }
                }
            }
            Remove(i) => {
                if let Some(k) = o.watches.keys().nth(i).cloned() {
                    o.watches.remove(&k);
                }
                self.monitor.reset_alerts();
                self.reorder();
            }
            Threshold(v) => {
                o.threshold = v;
                self.monitor.reset_alerts();
            }
            Hold(v) => {
                o.hold = v;
                self.monitor.reset_alerts();
            }
            Capture => o.capture = !o.capture,
            Alerts => {
                if !self.headless {
                    let path = prefs::config_dir().join("Alerts");
                    if let Err(e) = std::fs::create_dir_all(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|_| prefs::open_folder(&path))
                    {
                        self.note(e);
                    }
                }
                return;
            }
            Speed(v) => o.speed = v,
            Radius(v) => o.radius = v,
            Density(v) => o.density = v,
            Dots(v) => {
                o.dots = v;
                self.sync_tray(w);
            }
            Alpha(v) => o.alpha = v,
            Slim => o.slim = !o.slim,
            Snap => o.snap = !o.snap,
            Hide(v) => {
                if v != View::Processes {
                    toggle(&mut o.hidden, v);
                    if o.hidden.contains(&self.prefs.start_view) {
                        self.prefs.start_view = View::Processes;
                    }
                }
            }
            Up(i) => {
                if i > 0 && i < o.nav.len() {
                    o.nav.swap(i, i - 1);
                }
            }
            Column(i) => {
                if i > 0 && i < COLS.len() {
                    toggle(&mut o.columns, COLS[i].to_owned());
                }
            }
            Freeze => o.freeze = !o.freeze,
            ResetGrid => {
                o.columns.clear();
                o.widths.clear();
                o.detail = 298;
                o.freeze = true;
            }
            ResetNav => {
                o.nav = View::ALL.to_vec();
                o.hidden.clear();
            }
            _ => {
                self.time_edit(edit, w, cx);
                return;
            }
        }
        if self
            .studio
            .time
            .track
            .as_ref()
            .is_some_and(|k| !self.prefs.studio.watches.contains_key(k))
        {
            self.studio.time = Default::default();
        }
        self.save_prefs(cx);
        cx.notify();
    }
    pub fn context(
        &self,
        pos: Point<Pixels>,
        key: monitor::Key,
        name: &str,
        s: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        use Edit::*;
        let p = colors(self.dark);
        let marked = self.prefs.studio.watches.contains_key(&name.to_lowercase());
        let mut menu = column()
            .absolute()
            .top(px(f32::from(pos.y).min(f32::from(s.height) - 262.).max(4.)))
            .left(px(f32::from(pos.x).min(f32::from(s.width) - 226.).max(4.)))
            .w(px(218.))
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .bg(p.card)
            .shadow_lg()
            .child(
                bold(format!("{}   ·   {}", name, key.0), 13., p.ink)
                    .truncate()
                    .m(px(6.)),
            );
        for (id, cmd, label) in [
            ("ctx-inspect", Detail, "查看详情与预警"),
            (
                "ctx-watch",
                Watch,
                if marked {
                    "取消关注"
                } else {
                    "关注并置顶"
                },
            ),
            ("ctx-pid", CopyPid, "复制 PID"),
            ("ctx-row", Copy, "复制整行"),
            ("ctx-path", Folder, "打开文件位置"),
            ("ctx-props", Properties, "属性"),
        ] {
            if self.live.is_some() && matches!(cmd, Folder | Properties) {
                continue;
            }
            menu = menu.child(
                self.btn(id, Cmd::Studio(cmd), "", label, "", cx)
                    .w_full()
                    .justify_start(),
            );
        }
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(|a, _, _, cx| {
                    a.studio.popup = None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            ))
            .child(menu.occlude())
    }
    pub fn resize_control(&mut self, x: f32, cx: &mut Context<Self>) {
        match self.studio.drag {
            Some(Drag::Column(n, start, width)) => {
                self.prefs.studio.widths.insert(
                    n.into(),
                    (width + x - start).clamp(if n == "进程名" { 125. } else { 54. }, 520.) as u16,
                );
            }
            Some(Drag::Pane(start, width)) => {
                self.prefs.studio.detail = (width + start - x).clamp(256., 500.) as u16
            }
            _ => return,
        }
        cx.notify();
    }
    pub fn studio_settings(
        &self,
        p: shell::Palette,
        appearance: bool,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        use Edit::*;
        let mut list = vec![];
        let o = &self.prefs.studio;
        let mut card = |id: &'static str,
                        title: &'static str,
                        desc: &str,
                        items: Vec<(&'static str, bool, Edit)>| {
            if !self.setting_matches(&format!("{title} {desc}")) {
                return;
            }
            let mut wrap = row().gap(px(6.)).flex_wrap().w_full();
            for (i, (label, on, e)) in items.into_iter().enumerate() {
                wrap = wrap.child(self.setting_chip(p, id, i, label, on, Cmd::Studio(e), cx));
            }
            list.push(self.setting_card_body(
                p,
                title,
                self.setting_desc(p, desc.to_string()),
                wrap,
            ));
        };
        if !appearance {
            card(
                "alert-percent",
                "内存预警",
                "物理内存持续超限后提示工作集前三名。开启托盘通知可接收后台提醒。",
                [
                    (0, "关闭"),
                    (70, "70%"),
                    (75, "75%"),
                    (80, "80%"),
                    (85, "85%"),
                    (90, "90%"),
                    (95, "95%"),
                ]
                .map(|(v, n)| (n, v == o.threshold, Threshold(v)))
                .to_vec(),
            );
            card(
                "alert-hold",
                "超限持续时间",
                "同一次超限只提醒一次，两次提醒至少间隔 5 分钟。",
                [
                    (10, "10 秒"),
                    (30, "30 秒"),
                    (60, "1 分钟"),
                    (180, "3 分钟"),
                ]
                .map(|(v, n)| (n, v == o.hold, Hold(v)))
                .to_vec(),
            );
            card(
                "alert-capture",
                "预警快照",
                "自动保存会在本机 Alerts 中保留进程名和内存数据，达到 20 份时停止保存。",
                vec![
                    (
                        if o.capture {
                            "已开启自动保存"
                        } else {
                            "自动保存快照"
                        },
                        o.capture,
                        Capture,
                    ),
                    ("打开文件夹", false, Alerts),
                ],
            );
            if self.setting_matches("关注进程 预警 收藏 工作集") {
                let mut watches = column().gap(px(6.));
                for (i, (name, v)) in o.watches.iter().enumerate() {
                    watches = watches.child(
                        row()
                            .child(text(name.clone(), 13., p.ink).truncate())
                            .child(spacer())
                            .child(text(
                                if *v == 0 {
                                    "仅关注".into()
                                } else {
                                    format!("≥ {v} MiB")
                                },
                                12.,
                                p.muted,
                            ))
                            .child(self.setting_chip(
                                p,
                                "unwatch",
                                i,
                                "移除",
                                false,
                                Cmd::Studio(Remove(i)),
                                cx,
                            )),
                    );
                }
                if let Some(msg) = &self.monitor.last_alert {
                    watches = watches.child(text(msg.clone(), 12., p.muted));
                }
                list.push(self.setting_card_body(
                    p,
                    "关注进程",
                    self.setting_desc(
                        p,
                        "右键进程可关注同名程序。单独预警按所有同名进程的工作集合计。",
                    ),
                    watches,
                ));
            }
        } else {
            card(
                "speed",
                "动效速度",
                "窗口切换、曲线和列表过渡。遵循系统减少动态效果设置。",
                ["极速", "标准", "柔和", "关闭"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| (n, o.speed == i as u8, Speed(i as u8)))
                    .collect(),
            );
            card(
                "radius",
                "圆角",
                "调整设置卡片、表格和详情面板的圆角。",
                [(0, "直角"), (5, "小"), (9, "标准"), (16, "大")]
                    .map(|(v, n)| (n, o.radius == v, Radius(v)))
                    .to_vec(),
            );
            card(
                "density",
                "界面密度",
                "调整数据表格行高。",
                ["紧凑", "标准", "宽松"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| (n, o.density == i as u8, Density(i as u8)))
                    .collect(),
            );
            card(
                "mini-alpha",
                "迷你窗口",
                "透明度仅在迷你视图生效。开启贴边吸附后，拖到屏幕边缘自动对齐。",
                vec![
                    ("60%", o.alpha == 60, Alpha(60)),
                    ("80%", o.alpha == 80, Alpha(80)),
                    ("100%", o.alpha == 100, Alpha(100)),
                    ("紧凑模式", o.slim, Slim),
                    ("贴边吸附", o.snap, Snap),
                ],
            );
            let mut cols = COLS
                .iter()
                .enumerate()
                .skip(1)
                .map(|(i, &n)| (n, !o.columns.contains(&n.to_string()), Column(i)))
                .collect::<Vec<_>>();
            cols.extend([
                ("固定进程名", o.freeze, Freeze),
                ("恢复默认", false, ResetGrid),
            ]);
            card(
                "grid-cols",
                "进程列",
                "选择显示的列，拖动表头右边缘调整列宽。导出保留所有列。",
                cols,
            );
            if self.setting_matches("导航 顺序 隐藏 侧栏 排序") {
                let mut nav = column().gap(px(5.));
                for (i, &v) in o.nav.iter().enumerate() {
                    let hidden = o.hidden.contains(&v);
                    let mut line = row()
                        .gap(px(6.))
                        .child(text(v.title(), 13., p.ink))
                        .child(spacer());
                    if i > 0 {
                        line = line.child(self.setting_chip(
                            p,
                            "nav-up",
                            i,
                            "上移",
                            false,
                            Cmd::Studio(Up(i)),
                            cx,
                        ));
                    }
                    if v != View::Processes {
                        line = line.child(self.setting_chip(
                            p,
                            "nav-show",
                            i,
                            if hidden { "已隐藏" } else { "显示" },
                            !hidden,
                            Cmd::Studio(Hide(v)),
                            cx,
                        ));
                    }
                    nav = nav.child(line);
                }
                nav = nav.child(row().child(self.setting_chip(
                    p,
                    "nav-reset",
                    0,
                    "恢复默认",
                    false,
                    Cmd::Studio(ResetNav),
                    cx,
                )));
                list.push(self.setting_card_body(
                    p,
                    "侧栏导航",
                    self.setting_desc(p, "进程页始终保留。隐藏启动页面时默认回到进程页。"),
                    nav,
                ));
            }
        }
        list
    }
}
