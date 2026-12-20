//! Full-page settings view and the live application of preference changes.
//!
//! The structure follows Argus's settings page: a category rail with search,
//! grouped cards with titles/descriptions, and right-aligned controls. Only
//! settings that YukiLume can genuinely honor are offered; the page stays
//! responsive down to the mini window by switching to category chips and
//! stacked card layouts.
use super::*;
use crate::accent;
use crate::model::UnitStyle;
use crate::motion;
use crate::prefs::{
    self, AccentMode, Change, CloseBehavior, FontScale, Hotkey, Link, Prefs, RibbonMode, ThemePref,
    UNIT_CHOICES,
};
use crate::shell::{Palette, bold, colors, column, icon, row, spacer, text};
use gpui_kit::prelude::FluentBuilder;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Appearance,
    Background,
    Data,
    Shortcuts,
    Permissions,
    Config,
}

impl Section {
    pub const ALL: [Self; 6] = [
        Self::Appearance,
        Self::Background,
        Self::Data,
        Self::Shortcuts,
        Self::Permissions,
        Self::Config,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Appearance => "settings-appearance",
            Self::Background => "settings-background",
            Self::Data => "settings-data",
            Self::Shortcuts => "settings-shortcuts",
            Self::Permissions => "settings-permissions",
            Self::Config => "settings-config",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "外观与显示",
            Self::Background => "启动与后台",
            Self::Data => "数据与采样",
            Self::Shortcuts => "快捷键",
            Self::Permissions => "权限与扫描",
            Self::Config => "设置与关于",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "\u{e706}",
            Self::Background => "\u{e896}",
            Self::Data => "\u{e9f9}",
            Self::Shortcuts => "\u{e765}",
            Self::Permissions => "\u{ea18}",
            Self::Config => "\u{e946}",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Appearance => "主题、界面字体与进程页显示。",
            Self::Background => "登录启动、托盘行为与后台采样。",
            Self::Data => "采样间隔、字节单位与定时清理。",
            Self::Shortcuts => "全局快捷键与当前窗口快捷键。",
            Self::Permissions => "当前权限、管理员重启与扫描说明。",
            Self::Config => "软件更新、配置文件与诊断信息。",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Confirm {
    Reset,
    Relaunch,
    Import,
}

fn interval_label(seconds: u64) -> &'static str {
    match seconds {
        1 => "1 秒",
        2 => "2 秒",
        5 => "5 秒",
        10 => "10 秒",
        30 => "30 秒",
        _ => "自定义",
    }
}

fn unit_label(style: UnitStyle) -> &'static str {
    match style {
        UnitStyle::Iec => "二进制 IEC",
        UnitStyle::Traditional => "传统 1024",
        UnitStyle::Si => "十进制 SI",
    }
}

fn system_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn color_dot(p: Palette, value: u32) -> Div {
    div()
        .size(px(14.))
        .flex_none()
        .rounded_full()
        .bg(rgb(value))
        .border_1()
        .border_color(p.border)
}

impl Atlas {
    pub(super) fn refresh_login(&mut self, cx: &mut Context<Self>) {
        if !self.headless {
            let state = login::status();
            if state != self.login {
                self.login = state;
                cx.notify();
            }
        }
    }

    pub(super) fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        self.settings_open = true;
        self.refresh_login(cx);
        self.picker.expanded = false;
        self.settings_confirm = None;
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn select_settings_section(
        &mut self,
        section: Section,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_section = section;
        if section == Section::Background {
            self.refresh_login(cx);
        }
        self.picker.expanded = false;
        self.settings_confirm = None;
        if !self.settings_query.is_empty() {
            self.settings_query.clear();
            self.settings_search
                .update(cx, |s, cx| s.set_value("", w, cx));
        }
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn clear_settings_query(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.settings_query.clear();
        self.settings_confirm = None;
        self.settings_search.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx);
        });
        cx.notify();
    }

    pub(super) fn open_font_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.settings_confirm = None;
        self.font_query.clear();
        self.font_search.update(cx, |s, cx| s.set_value("", w, cx));
        self.panel = Some(Panel::Font);
        cx.notify();
    }

    pub(super) fn resolved_dark(&self, appearance: WindowAppearance) -> bool {
        match self.prefs.theme {
            ThemePref::System => system_dark(appearance),
            ThemePref::Light => false,
            ThemePref::Dark => true,
        }
    }

    pub(super) fn sync_accent_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let text = self.prefs.accent_color.clone();
        self.picker.sync(&text);
        self.accent_input
            .update(cx, |state, cx| state.set_value(text, w, cx));
    }

    /// Applies all live preferences to the running UI. Used by individual
    /// changes as well as import and reset.
    pub(super) fn apply_live(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.system_dark = system_dark(w.appearance());
        self.dark = self.resolved_dark(w.appearance());
        model::set_font_scale(self.prefs.font_scale.percent());
        w.set_rem_size(px(16. * model::font_scale()));
        self.update_theme(cx);
        model::set_unit_style(self.prefs.units);
        self.monitor.reset_alerts();
        self.interval = self.prefs.interval;
        self.notifications = self.prefs.notify;
        self.collapsed = self.prefs.sidebar_collapsed;
        self.pinned = self.prefs.pinned;
        tray::topmost(w, self.pinned);
        self.reorder();
        self.sync_tray(w);
        cx.notify();
    }

    pub(super) fn save_prefs(&mut self, _cx: &mut Context<Self>) -> bool {
        if self.headless {
            return true;
        }
        match prefs::save(&self.prefs) {
            Ok(()) => self.settings_error = None,
            Err(e) => {
                self.settings_error = Some(e.clone());
                self.note(format!("设置未能保存：{e}"));
                return false;
            }
        }
        true
    }

    // Switching themes or accents should not sort the current table or
    // touch the native window, tray and hotkey state.
    fn update_theme(&mut self, cx: &mut Context<Self>) {
        accent::set_base(self.prefs.accent_base());
        shell::theme(self.dark, prefs::resolve_font(&self.prefs, &self.fonts), cx);
        cx.notify();
    }

    pub(super) fn commit_accent(&mut self, cx: &mut Context<Self>) {
        if self.prefs.accent_mode == AccentMode::Custom {
            crate::swatches::remember(&mut self.prefs.recent_colors, &self.prefs.accent_color);
        }
        self.update_theme(cx);
        if self.save_prefs(cx) {
            self.note(format!("已应用主题颜色 {}", accent::hex(accent::base())));
        }
    }

    pub(super) fn change_setting(
        &mut self,
        change: Change,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            Change::Theme(theme) => {
                let was_dark = self.dark;
                self.prefs.theme = theme;
                self.system_dark = system_dark(w.appearance());
                self.dark = self.resolved_dark(w.appearance());
                if was_dark != self.dark && !cx.reduce_motion() {
                    self.reveal = Some(motion::Reveal {
                        origin: w.mouse_position(),
                        start: Instant::now(),
                    });
                }
                self.update_theme(cx);
                self.save_prefs(cx);
            }
            Change::FontScale(scale) => {
                self.prefs.font_scale = scale;
                model::set_font_scale(scale.percent());
                w.set_rem_size(px(16. * model::font_scale()));
                self.save_prefs(cx);
                cx.notify();
            }
            Change::AccentMode(mode) => {
                self.prefs.accent_mode = mode;
                self.picker.expanded = false;
                self.accent_error = None;
                if mode == AccentMode::Custom {
                    self.sync_accent_input(w, cx);
                }
                self.commit_accent(cx);
            }
            Change::AccentColor(value) => {
                self.prefs.accent_mode = AccentMode::Custom;
                self.prefs.accent_color = accent::hex(value);
                self.accent_error = None;
                self.sync_accent_input(w, cx);
                self.commit_accent(cx);
            }
            Change::Font(index) => {
                let Some(family) = self.fonts.get(index).cloned() else {
                    return;
                };
                self.prefs.font = if index == 0 { None } else { Some(family) };
                if self.panel == Some(Panel::Font) {
                    self.panel = None;
                    w.focus(&self.focus, cx);
                }
                self.apply_live(w, cx);
                self.save_prefs(cx);
            }
            Change::Ribbon(mode) => {
                self.prefs.ribbon = mode;
                self.save_prefs(cx);
            }
            Change::Units(units) => {
                self.prefs.units = units;
                model::set_unit_style(units);
                self.save_prefs(cx);
                self.sync_tray(w);
            }
            Change::StartView(view) => {
                self.prefs.start_view = view;
                if self.save_prefs(cx) {
                    self.note("启动页面将在下次启动时生效");
                }
            }
            Change::Interval(seconds) => {
                if prefs::INTERVALS.contains(&seconds) {
                    self.prefs.interval = seconds;
                    self.interval = seconds;
                    self.save_prefs(cx);
                    self.sync_tray(w);
                }
            }
            Change::BackgroundInterval(seconds) => {
                if prefs::INTERVALS.contains(&seconds) {
                    self.prefs.background_interval = seconds;
                    self.save_prefs(cx);
                    self.sync_tray(w);
                }
            }
            Change::AutoStart(mode) => {
                if self.headless {
                    return;
                }
                let result = login::set(&self.login, mode);
                if result.is_ok() {
                    self.login_warning = None;
                }
                if result.is_ok() && mode != login::Mode::Off && self.login_instance.is_none() {
                    self.login_instance = login::Instance::start(false).ok().flatten();
                }
                self.refresh_login(cx);
                match result {
                    Ok(()) => self.note(match mode {
                        login::Mode::Off => "已移除当前账户的登录启动项",
                        login::Mode::Tray => "已登记登录启动，下次登录时在托盘运行",
                        login::Mode::Window => "已登记登录启动，下次登录时显示主窗口",
                    }),
                    Err(e) => self.note(e),
                }
            }
            Change::CloseBehavior(behavior) => {
                self.prefs.set_close_behavior(behavior);
                self.save_prefs(cx);
                self.sync_tray(w);
            }
            Change::AutoCheckUpdates(on) => {
                self.prefs.auto_check_updates = on;
                self.save_prefs(cx);
            }
            Change::TrayPercent(on) => {
                self.prefs.tray_percent = on;
                self.save_prefs(cx);
                self.sync_tray(w);
            }
            Change::Notify(on) => {
                self.prefs.notify = on;
                self.notifications = on;
                self.save_prefs(cx);
                self.sync_tray(w);
            }
            Change::Hotkey(hotkey) => {
                self.prefs.hotkey = hotkey;
                self.save_prefs(cx);
                self.sync_tray(w);
            }
            Change::HideSystem(on) => {
                self.prefs.hide_system = on;
                self.reorder();
                self.save_prefs(cx);
            }
            Change::Heat(on) => {
                self.prefs.heat = on;
                self.save_prefs(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn apply_import(
        &mut self,
        mut imported: Prefs,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        imported.sanitize();
        // Automatic capture is a local opt-in. A theme or preference import cannot enable it.
        imported.studio.capture = self.prefs.studio.capture;
        imported.auto_check_updates = self.prefs.auto_check_updates;

        if !self.headless
            && let Err(e) = prefs::save(&imported)
        {
            self.settings_error = Some(e.clone());
            self.note(format!("导入未生效：{e}"));
            cx.notify();
            return;
        }
        self.settings_error = None;
        self.prefs = imported;
        self.monitor.reset_alerts();
        self.studio.time = Default::default();
        self.picker.expanded = false;
        self.settings_confirm = None;
        self.accent_error = None;
        self.sync_accent_input(w, cx);
        self.apply_live(w, cx);
        self.note("已导入设置，启动页面将在下次启动时生效");
        cx.notify();
    }

    pub(super) fn reset_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.settings_confirm = None;
        if !self.headless
            && let Err(e) = prefs::reset_file(&prefs::config_path())
        {
            self.settings_error = Some(e.clone());
            self.note(format!("未能重置设置：{e}"));
            cx.notify();
            return;
        }
        self.settings_error = None;
        self.prefs = Prefs::default();
        self.picker.expanded = false;
        if !self.headless
            && let Err(e) = login::reset()
        {
            self.note(format!("偏好已重置。{e}"));
        } else {
            self.note("已恢复默认设置");
        }
        self.refresh_login(cx);
        self.accent_error = None;
        self.sync_accent_input(w, cx);
        self.apply_live(w, cx);
        cx.notify();
    }

    pub(super) fn relaunch_admin(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.settings_confirm = None;
        if self.admin {
            self.note("当前已是管理员权限");
            cx.notify();
            return;
        }
        if !self.save_prefs(cx) {
            cx.notify();
            return;
        }
        let resume = self.timer.enabled();
        if resume {
            self.timer.suspend();
        }
        match prefs::relaunch_elevated() {
            Ok(()) => {
                self.quitting = true;
                w.remove_window();
            }
            Err(e) => {
                if resume {
                    self.timer.restore();
                }
                self.note(e);
                cx.notify();
            }
        }
    }

    fn hotkey_summary(&self) -> (String, bool) {
        if self.prefs.hotkey == Hotkey::Off {
            return ("未启用".into(), false);
        }
        let label = self.prefs.hotkey.label();
        let Some(tray) = &self.tray else {
            return ("系统托盘不可用，无法注册".into(), true);
        };
        if !tray.is_alive() {
            return ("系统托盘线程不可用，无法注册".into(), true);
        }
        match tray.hotkey_state() {
            HotkeyState::Active => (format!("已启用：{label}"), false),
            HotkeyState::Failed => ("无法注册：组合可能已被占用".into(), true),
            HotkeyState::Off | HotkeyState::Pending => ("正在注册…".into(), false),
        }
    }

    pub(super) fn diagnostics(&self) -> String {
        let s = &self.snap.system;
        let theme = match self.prefs.theme {
            ThemePref::System => format!(
                "跟随系统（当前{}）",
                if self.dark { "深色" } else { "浅色" }
            ),
            ThemePref::Light => "浅色".into(),
            ThemePref::Dark => "深色".into(),
        };
        let theme_color = match self.prefs.accent_mode {
            AccentMode::System => {
                format!("跟随系统（Windows {}）", accent::hex(accent::system()))
            }
            AccentMode::Custom => format!("自定义（{}）", self.prefs.accent_color),
        };
        let font_scale = format!(
            "{}（{}%）",
            self.prefs.font_scale.label(),
            self.prefs.font_scale.percent()
        );
        let tray = if self.tray_ready() {
            "已连接"
        } else if self.tray.as_ref().is_some_and(Tray::is_alive) {
            "正在连接"
        } else if self.tray.is_some() {
            "不可用"
        } else {
            "未启用"
        };
        let timer = if self.timer.enabled() {
            format!(
                "每 {} 分钟，下次约 {} 秒后",
                self.timer.minutes,
                self.timer.remaining().unwrap_or(0)
            )
        } else {
            "未启用".into()
        };
        let hotkey = self.hotkey_summary().0;
        format!(
            "YukiLume {}\n权限：{}\n配置：{}\n主题：{}\n主题颜色：{}\n界面字体：{}\n界面字号：{}\n显示缩放：{}%\n采样：前台 {} 秒 / 后台 {} 秒\n字节单位：{}\n启动页面：{}\n关闭窗口：{}\n托盘：{}\n全局快捷键：{}\n定时清理：{}\n样本：{}，进程 {} 个，已用 {} / {}，可用 {}\n",
            env!("CARGO_PKG_VERSION"),
            if self.admin {
                "管理员"
            } else {
                "标准权限"
            },
            prefs::config_path().display(),
            theme,
            theme_color,
            prefs::resolve_font(&self.prefs, &self.fonts),
            font_scale,
            (self.dpi_scale * 100.).round() as u32,
            self.prefs.interval,
            self.prefs.background_interval,
            unit_label(self.prefs.units),
            self.prefs.start_view.title(),
            self.prefs.close_behavior().label(),
            tray,
            hotkey,
            timer,
            local_time(s.timestamp_ms, true),
            s.process_count,
            bytes(s.total.saturating_sub(s.available)),
            bytes(s.total),
            bytes(s.available),
        )
    }

    pub(super) fn setting_matches(&self, haystack: &str) -> bool {
        prefs::matches(&self.settings_query, haystack)
    }

    pub(super) fn setting_desc(&self, p: Palette, content: impl IntoElement) -> Div {
        div()
            .text_size(model::font_px(12.5))
            .line_height(model::font_px(19.))
            .text_color(p.muted)
            .child(content)
    }

    fn card_shell(&self, p: Palette, inner: Div) -> Div {
        div()
            .w_full()
            .rounded(px(self.prefs.studio.radius as f32))
            .border_1()
            .border_color(p.border)
            .bg(p.card)
            .px(px(15.))
            .py(px(13.))
            .child(inner)
    }

    fn setting_card(
        &self,
        p: Palette,
        stacked: bool,
        title: &'static str,
        desc: Div,
        control: Option<AnyElement>,
    ) -> Div {
        let heading = column()
            .gap(px(3.))
            .flex_1()
            .min_w_0()
            .child(bold(title, 14., p.ink))
            .child(desc);
        let inner = if stacked {
            column()
                .gap(px(10.))
                .w_full()
                .child(heading)
                .when_some(control, |d, control| d.child(control))
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .w_full()
                .child(heading)
                .when_some(control, |d, control| d.child(control))
        };
        self.card_shell(p, inner)
    }

    pub(super) fn setting_card_body(
        &self,
        p: Palette,
        title: &'static str,
        desc: Div,
        body: Div,
    ) -> Div {
        self.card_shell(
            p,
            column()
                .gap(px(9.))
                .w_full()
                .child(bold(title, 14., p.ink))
                .child(desc)
                .child(body),
        )
    }

    fn secondary_button(
        &self,
        p: Palette,
        id: &'static str,
        cmd: Cmd,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.btn(id, cmd, "", label, "", cx)
            .border_1()
            .border_color(p.border)
            .bg(p.card)
    }

    fn setting_choice(
        &self,
        p: Palette,
        key: &'static str,
        index: usize,
        label: &'static str,
        selected: bool,
        cmd: Cmd,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id((key, index))
            .flex_1()
            .h(px(30.))
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .text_color(if selected { p.ink } else { p.muted })
            .when(!selected, |d| {
                d.hover(move |s| s.bg(p.hover).text_color(p.ink))
            })
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |a, _, w, cx| a.command(cmd, w, cx)))
            .child(
                div()
                    .text_size(model::font_px(13.))
                    .whitespace_nowrap()
                    .child(label),
            )
    }

    pub(super) fn setting_choices(
        &self,
        p: Palette,
        key: &'static str,
        options: &[(&'static str, bool, Cmd)],
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = options.len().max(1);
        let track = width.as_f32();
        let segment = ((track - 6.0 - 2.0 * (count as f32 - 1.0)) / count as f32).max(0.0);
        let selected = options
            .iter()
            .position(|(_, selected, _)| *selected)
            .unwrap_or(0) as f32;
        let underline_left = ((segment - 16.0) / 2.0).max(0.0);
        // One sliding indicator (selected pill + accent underline) travels
        // between the equal-width options. A spring keeps it interruptible
        // when the user clicks through options quickly.
        let indicator = div()
            .absolute()
            .top(px(3.))
            .left(px(3.))
            .h(px(30.))
            .w(px(segment))
            .rounded(px(4.))
            .bg(p.card)
            .shadow_xs()
            .with_spring(
                (key, usize::MAX),
                motion::index_spring(selected),
                move |this, position| {
                    let position = position.clamp(0.0, (count - 1) as f32);
                    this.left(px(3.0 + position * (segment + 2.0)))
                },
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(underline_left))
                    .h(px(3.))
                    .w(px(16.))
                    .rounded(px(2.))
                    .bg(p.accent),
            );
        let mut bar = row()
            .relative()
            .rounded(px(6.))
            .p(px(3.))
            .bg(p.body)
            .w(width)
            .gap(px(2.))
            .child(indicator);
        for (index, (label, selected, cmd)) in options.iter().enumerate() {
            bar = bar.child(self.setting_choice(p, key, index, label, *selected, *cmd, cx));
        }
        bar
    }

    pub(super) fn setting_chip(
        &self,
        p: Palette,
        key: &'static str,
        index: usize,
        label: &'static str,
        selected: bool,
        cmd: Cmd,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id((key, index))
            .h(px(30.))
            .px(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { p.accent } else { p.border })
            .cursor_pointer()
            .when(selected, |d| d.bg(p.selected).text_color(p.accent))
            .when(!selected, |d| {
                d.bg(p.card)
                    .text_color(p.muted)
                    .hover(move |s| s.bg(p.hover))
            })
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |a, _, w, cx| a.command(cmd, w, cx)))
            .child(
                div()
                    .text_size(model::font_px(12.5))
                    .whitespace_nowrap()
                    .child(label),
            )
    }

    fn setting_toggle(
        &self,
        p: Palette,
        key: &'static str,
        on: bool,
        cmd: Cmd,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let knob = div()
            .absolute()
            .top(px(3.))
            .left(px(3.))
            .size(px(18.))
            .rounded_full()
            .bg(if on { rgb(0xffffff) } else { p.card })
            .with_spring(
                (key, usize::MAX),
                motion::control_spring_animation(if on { 1.0 } else { 0.0 }),
                |this, position| this.left(px(3.0 + position * 18.0)),
            );
        row()
            .id(key)
            .relative()
            .flex_none()
            .w(px(42.))
            .h(px(24.))
            .rounded_full()
            .bg(if on { p.accent } else { p.border })
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |a, _, w, cx| a.command(cmd, w, cx)))
            .child(knob)
    }

    pub(super) fn accent_swatch(
        &self,
        p: Palette,
        index: usize,
        value: u32,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        row()
            .id(("accent-swatch", index))
            .size(px(24.))
            .justify_center()
            .rounded_full()
            .bg(rgb(value))
            .border_2()
            .border_color(if selected { p.ink } else { p.border })
            .cursor_pointer()
            .hover(move |s| s.opacity(0.85))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |a, _, w, cx| {
                a.command(Cmd::Set(Change::AccentColor(value)), w, cx)
            }))
            .when(selected, |d| {
                d.child(icon("\u{e73e}", 11.).text_color(rgb(accent::contrast_ink(value))))
            })
            .tooltip(move |w, cx| Tooltip::new(accent::hex(value)).build(w, cx))
    }

    fn confirm_row(
        &self,
        p: Palette,
        message: &'static str,
        confirm_label: &'static str,
        confirm_cmd: Cmd,
        cx: &mut Context<Self>,
    ) -> Div {
        column()
            .gap(px(8.))
            .w_full()
            .child(
                div()
                    .text_size(model::font_px(12.5))
                    .line_height(model::font_px(19.))
                    .text_color(p.warn)
                    .child(message),
            )
            .child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(
                        self.btn(
                            "settings-confirm-yes",
                            confirm_cmd,
                            "",
                            confirm_label,
                            "",
                            cx,
                        )
                        .bg(p.accent)
                        .text_color(p.on_accent),
                    )
                    .child(self.secondary_button(
                        p,
                        "settings-confirm-no",
                        Cmd::SettingsCancel,
                        "取消",
                        cx,
                    )),
            )
    }

    fn shortcut_rows(&self, p: Palette) -> Div {
        let items = [
            ("F5", "刷新当前视图或重新扫描"),
            ("Ctrl+F", "搜索当前表格（在设置页中搜索设置）"),
            ("Ctrl+S", "保存快照"),
            ("Ctrl+O", "打开快照"),
            ("Ctrl+D", "选择两份快照对比进程"),
            ("Ctrl+E", "导出当前表格为 CSV"),
            ("Ctrl+C", "复制选中的表格行"),
            ("Esc", "返回上一步、关闭对话框或清空搜索"),
            ("单击托盘图标", "显示并激活主窗口"),
            ("右键托盘图标", "打开托盘菜单"),
        ];
        let mut list = column().gap(px(6.)).w_full();
        for (keys, desc) in items {
            list = list.child(
                row()
                    .items_start()
                    .gap(px(12.))
                    .w_full()
                    .child(div().w(px(116.)).flex_none().child(bold(keys, 12.5, p.ink)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(model::font_px(12.5))
                            .line_height(model::font_px(19.))
                            .text_color(p.muted)
                            .child(desc),
                    ),
            );
        }
        list
    }

    fn bullet_rows(&self, p: Palette, items: &[&'static str]) -> Div {
        let mut list = column().gap(px(5.)).w_full();
        for item in items {
            list = list.child(
                row()
                    .items_start()
                    .gap(px(8.))
                    .w_full()
                    .child(
                        div()
                            .mt(px(7.))
                            .size(px(4.))
                            .flex_none()
                            .rounded_full()
                            .bg(p.muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(model::font_px(12.5))
                            .line_height(model::font_px(19.))
                            .text_color(p.muted)
                            .child(*item),
                    ),
            );
        }
        list
    }

    fn appearance_cards(&self, p: Palette, stacked: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = Vec::new();
        if self.setting_matches("外观 主题 浅色 深色 跟随系统 theme appearance") {
            let options = ThemePref::ALL.map(|(value, label)| {
                (
                    label,
                    self.prefs.theme == value,
                    Cmd::Set(Change::Theme(value)),
                )
            });
            let control = self
                .setting_choices(p, "settings-theme", &options, px(330.), cx)
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "主题",
                self.setting_desc(
                    p,
                    "跟随 Windows 的应用模式，或固定为浅色 / 深色。标题栏按钮可快速切换。",
                ),
                Some(control),
            ));
        }

        if self.setting_matches(
            "主题颜色 强调色 主题色 颜色 收藏 最近使用 配色 导入配色 导出配色 自定义 跟随系统 更多自定义 调色板 圆形色谱图 色轮 色相 取色 饱和度 明度 亮度 color wheel spectrum hsv theme",
        ) {
            let mode = self.prefs.accent_mode;
            let options = AccentMode::ALL.map(|(value, label)| {
                (
                    label,
                    mode == value,
                    Cmd::Set(Change::AccentMode(value)),
                )
            });
            let mut body = column().gap(px(10.)).min_w_0();
            body = body.child(
                row()
                    .gap(px(10.))
                    .items_center()
                    .child(text("颜色来源", 12.5, p.muted))
                    .child(self.setting_choices(
                        p,
                        "settings-accent-mode",
                        &options,
                        px(240.),
                        cx,
                    )),
            );
            if mode == AccentMode::Custom {
                let selected = self.picker.value();
                let mut swatches = row().flex_wrap().gap(px(6.));
                for (index, value) in accent::PRESETS.into_iter().enumerate() {
                    swatches = swatches.child(self.accent_swatch(
                        p,
                        index,
                        value,
                        selected == value,
                        cx,
                    ));
                }
                body = body.child(
                    row()
                        .gap(px(10.))
                        .items_center()
                        .child(text("预设", 12.5, p.muted))
                        .child(swatches),
                );
                body = body.child(
                    row()
                        .gap(px(8.))
                        .items_center()
                        .flex_wrap()
                        .child(color_dot(p, selected))
                        .child(
                            Input::new(&self.accent_input)
                                .bg(p.card)
                                .h(px(32.))
                                .w(px(132.))
                                .rounded(px(6.)),
                        )
                        .child(self.secondary_button(
                            p,
                            "accent-apply",
                            Cmd::ApplyAccent,
                            "应用",
                            cx,
                        ))
                        .child(self.btn(
                            "accent-more",
                            Cmd::TogglePicker,
                            if self.picker.expanded { "\u{e70e}" } else { "\u{e70d}" },
                            if self.picker.expanded { "收起色谱" } else { "更多自定义" },
                            "",
                            cx,
                        ).text_color(p.accent)),
                );
                if let Some(error) = &self.accent_error {
                    body = body.child(
                        div()
                            .text_size(model::font_px(12.))
                            .line_height(model::font_px(18.))
                            .text_color(p.warn)
                            .child(error.clone()),
                    );
                }
                if self.picker.expanded {
                    if stacked {
                        body = body.child(
                            row().w_full().justify_center()
                                .child(motion::page("accent-wheel", self.color_picker(p, cx))),
                        );
                    }
                    body = body.child(self.palette_library(p,cx))
                        .child(self.setting_desc(p, "圆心颜色最淡，松开鼠标保存。拖动时按 Esc 可撤销。"));
                }
            } else {
                body = body.child(
                    row()
                        .gap(px(8.))
                        .items_center()
                        .child(color_dot(p, accent::system()))
                        .child(text(
                            format!("当前 Windows 强调色：{}", accent::hex(accent::system())),
                            12.5,
                            p.muted,
                        )),
                );
            }
            let (light, dark) = accent::resolved_pair(accent::base());
            body = body.child(
                row()
                    .gap(px(12.))
                    .flex_wrap()
                    .items_center()
                    .child(text("应用效果", 12.5, p.muted))
                    .child(
                        row()
                            .gap(px(6.))
                            .items_center()
                            .child(color_dot(p, light))
                            .child(text(format!("浅色 {}", accent::hex(light)), 12., p.muted)),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .items_center()
                            .child(color_dot(p, dark))
                            .child(text(format!("深色 {}", accent::hex(dark)), 12., p.muted)),
                    ),
            );
            body = body.child(
                div()
                    .text_size(model::font_px(12.))
                    .line_height(model::font_px(18.))
                    .text_color(p.muted)
                    .child("为保证可读性，浅色和深色主题会分别调整颜色明度。"),
            );
            if mode == AccentMode::Custom && self.picker.expanded && !stacked {
                body = row().w_full().gap(px(18.)).items_start()
                    .child(body.flex_1())
                    .child(motion::page("accent-wheel", self.color_picker(p, cx)));
            }
            cards.push(self.setting_card_body(
                p,
                "主题颜色",
                self.setting_desc(p, "选中标记、按钮、图表与进程热力着色使用此颜色。可跟随 Windows 或自定义。"),
                body,
            ));
        }

        if self.setting_matches("界面字体 字体 显示 font typeface") {
            let family = prefs::resolve_font(&self.prefs, &self.fonts).to_string();
            let missing = prefs::font_missing(&self.prefs, &self.fonts);
            let desc = if missing {
                format!(
                    "已保存的字体“{}”未安装，当前使用默认字体 {family}。可重新选择字体。",
                    self.prefs.font.as_deref().unwrap_or("")
                )
            } else if self.prefs.font.is_some() {
                format!("当前使用：{family}。图标与标题标识仍使用系统字体。")
            } else {
                format!("当前使用默认字体：{family}。可选用本机已安装的字体。")
            };
            let desc = div()
                .text_size(model::font_px(12.5))
                .line_height(model::font_px(19.))
                .text_color(if missing { p.warn } else { p.muted })
                .child(desc);
            let control = self
                .secondary_button(p, "font-open", Cmd::OpenFontPicker, "选择字体…", cx)
                .into_any_element();
            cards.push(self.setting_card(p, stacked, "界面字体", desc, Some(control)));
        }

        if self.setting_matches("界面字号 字号 字体大小 文字大小 缩放 font size scale")
        {
            let options = FontScale::CHOICES.map(|(value, label)| {
                (
                    label,
                    self.prefs.font_scale == value,
                    Cmd::Set(Change::FontScale(value)),
                )
            });
            let control = self
                .setting_choices(p, "settings-font-scale", &options, px(360.), cx)
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "界面字号",
                self.setting_desc(p, "调整界面文字与图标的相对大小（小 90% / 标准 100% / 大 110% / 特大 125%）。布局宽度和表格行高保持不变；窗口较窄时文字可能换行或截断。Windows 显示缩放（DPI）由系统单独控制，界面会自动适配。"),
                Some(control),
            ));
        }

        if self.setting_matches("进程概况带 概况 曲线 ribbon overview") {
            let options = RibbonMode::ALL.map(|(value, label)| {
                (
                    label,
                    self.prefs.ribbon == value,
                    Cmd::Set(Change::Ribbon(value)),
                )
            });
            let control = self
                .setting_choices(p, "settings-ribbon", &options, px(330.), cx)
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "进程概况带",
                self.setting_desc(p, "进程页上方的五行内存曲线。自动模式在窗口空间不足时收起，隐藏后不再占用列表空间。"),
                Some(control),
            ));
        }

        if self.setting_matches("热力着色 着色 颜色 工作集 heat color") {
            let control = self
                .setting_toggle(
                    p,
                    "settings-heat",
                    self.prefs.heat,
                    Cmd::Set(Change::Heat(!self.prefs.heat)),
                    cx,
                )
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "进程表热力着色",
                self.setting_desc(
                    p,
                    "按工作集、私有工作集等数值大小为进程表单元格着色，便于快速定位大户。",
                ),
                Some(control),
            ));
        }

        if self.setting_matches("隐藏系统进程 会话0 系统进程 system hide") {
            let control = self
                .setting_toggle(
                    p,
                    "settings-hide-system",
                    self.prefs.hide_system,
                    Cmd::Set(Change::HideSystem(!self.prefs.hide_system)),
                    cx,
                )
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "隐藏系统进程",
                self.setting_desc(p, "在进程表中隐藏会话 0 的系统与服务进程。系统内存统计、曲线和概览仍包含全部进程。"),
                Some(control),
            ));
        }
        cards
    }

    fn login_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        use login::{Mode, State};
        let switch = |mode| Cmd::Set(Change::AutoStart(mode));
        let mut body = row().w_full().flex_wrap().gap(px(8.));
        let desc = match &self.login {
            State::Off | State::Current(_) => {
                let options = [
                    ("关闭", self.login == State::Off, switch(Mode::Off)),
                    (
                        "启动到托盘",
                        self.login == State::Current(Mode::Tray),
                        switch(Mode::Tray),
                    ),
                    (
                        "显示主窗口",
                        self.login == State::Current(Mode::Window),
                        switch(Mode::Window),
                    ),
                ];
                body = body.child(self.setting_choices(
                    p,
                    "settings-autostart",
                    &options,
                    px(300.),
                    cx,
                ));
                self.setting_desc(p, match self.login {
                    State::Off => "仅对当前账户生效。选择启动方式后，将在下次登录 Windows 时运行。",
                    State::Current(Mode::Tray) => "已登记托盘启动。单击托盘图标可打开窗口。若未启动，请检查 Windows 启动应用。",
                    _ => "已登记窗口启动。登录后显示下方选定的启动页面。若未启动，请检查 Windows 启动应用。",
                })
            }
            State::Other { path, mode } => {
                let caption = if *mode == Mode::Tray {
                    "托盘"
                } else {
                    "窗口"
                };
                let full_path = path.clone();
                body = body
                    .child(self.secondary_button(
                        p,
                        "login-repair",
                        switch(*mode),
                        "改用当前路径",
                        cx,
                    ))
                    .child(self.secondary_button(
                        p,
                        "login-remove",
                        switch(Mode::Off),
                        "移除启动项",
                        cx,
                    ));
                self.setting_desc(
                    p,
                    format!("启动项指向其他程序路径。改用当前路径将保留{caption}启动方式。"),
                )
                .child(
                    div()
                        .id("login-other-path")
                        .truncate()
                        .child(path.clone())
                        .tooltip(move |w, cx| Tooltip::new(full_path.clone()).build(w, cx)),
                )
            }
            State::Unknown => self.setting_desc(
                p,
                "同名启动项的命令无法识别。已保留原值，请在 Windows 中检查。",
            ),
            State::Unavailable(error) => self.setting_desc(p, error.clone()),
        };
        let desc = if let Some(error) = &self.login_warning {
            desc.child(
                div()
                    .text_color(p.warn)
                    .child(format!("自动迁移未完成。{error}")),
            )
        } else {
            desc
        };
        body = body.child(self.secondary_button(
            p,
            "login-windows",
            Cmd::OpenLink(Link::StartupApps),
            "Windows 启动应用",
            cx,
        ));
        self.setting_card_body(p, "登录 Windows 时启动", desc, body)
    }

    fn background_cards(&self, p: Palette, stacked: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = Vec::new();
        if self.setting_matches("登录 Windows 时启动 开机启动 自启动 自启 启动到托盘 显示主窗口 启动应用 修复路径 startup autostart login") {
            cards.push(self.login_card(p, cx));
        }

        if self.setting_matches("启动页面 默认页面 启动页 进程 概览 物理页 文件 start page")
        {
            let mut chips = row().flex_wrap().gap(px(6.)).w_full();
            for (index, view) in View::ALL.into_iter().enumerate() {
                chips = chips.child(self.setting_chip(
                    p,
                    "settings-start-view",
                    index,
                    view.title(),
                    self.prefs.start_view == view,
                    Cmd::Set(Change::StartView(view)),
                    cx,
                ));
            }
            cards.push(self.setting_card_body(
                p,
                "启动页面",
                self.setting_desc(
                    p,
                    "打开窗口时默认显示的页面。从托盘启动时，物理页和文件扫描会等到首次打开窗口。",
                ),
                chips,
            ));
        }

        if self
            .setting_matches("关闭窗口 关闭按钮 退出 托盘 询问 记住 close tray exit ask remember")
        {
            let options = CloseBehavior::ALL.map(|(value, label)| {
                (
                    label,
                    self.prefs.close_behavior() == value,
                    Cmd::Set(Change::CloseBehavior(value)),
                )
            });
            let control = self
                .setting_choices(p, "settings-close", &options, px(330.), cx)
                .into_any_element();
            let desc = if self.tray_ready() {
                "关闭窗口时的行为。「每次询问」会弹出选择并可勾选记住；「隐藏到托盘」保留后台采样与定时清理；「退出程序」会暂停清理，下次启动自动恢复。"
            } else {
                "关闭窗口时的行为。当前系统托盘不可用，关闭窗口将直接退出。"
            };
            cards.push(self.setting_card(
                p,
                stacked,
                "关闭窗口时",
                self.setting_desc(p, desc),
                Some(control),
            ));
        }

        if self.setting_matches("动态托盘图标 内存使用率 点阵 百分比 tray percentage dots")
        {
            let control = self
                .setting_toggle(
                    p,
                    "settings-tray-meter",
                    self.prefs.tray_percent,
                    Cmd::Set(Change::TrayPercent(!self.prefs.tray_percent)),
                    cx,
                )
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "托盘显示内存使用率",
                self.setting_desc(p, "悬停查看精确用量。暂停或查看快照时恢复应用图标。"),
                Some(control),
            ));
        }
        if self.prefs.tray_percent
            && self.setting_matches("动态托盘图标 内存使用率 点阵 百分比 tray percentage dots")
        {
            let mut styles = shell::row().gap(px(6.));
            for (i, name) in ["数字", "冰蓝点阵"].into_iter().enumerate() {
                styles = styles.child(self.setting_chip(
                    p,
                    "meter-style",
                    i,
                    name,
                    self.prefs.studio.dots == (i == 1),
                    Cmd::Studio(studio::Edit::Dots(i == 1)),
                    cx,
                ));
            }
            cards.push(self.setting_card(
                p,
                stacked,
                "托盘图标样式",
                self.setting_desc(p, "点阵由下向上点亮，达到 75% 变橙，90% 变红。"),
                Some(styles.into_any_element()),
            ));
        }
        if self.setting_matches("托盘通知 通知 提示 隐藏 tray notify notification") {
            let control = self
                .setting_toggle(
                    p,
                    "settings-notify",
                    self.prefs.notify,
                    Cmd::Set(Change::Notify(!self.prefs.notify)),
                    cx,
                )
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "托盘通知",
                self.setting_desc(p, "首次隐藏到托盘，以及隐藏或最小化期间的定时清理结果和后台任务错误会通过通知提示。单击通知可恢复窗口。"),
                Some(control),
            ));
        }

        if self.setting_matches("后台采样间隔 后台刷新 隐藏 最小化 interval background")
        {
            let options = prefs::INTERVALS.map(|seconds| {
                (
                    interval_label(seconds),
                    self.prefs.background_interval == seconds,
                    Cmd::Set(Change::BackgroundInterval(seconds)),
                )
            });
            let control = self
                .setting_choices(p, "settings-background-interval", &options, px(330.), cx)
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "后台采样间隔",
                self.setting_desc(p, "窗口隐藏到托盘或最小化时使用的采样间隔。定时清理不受影响；恢复窗口后切回前台采样间隔，数据过期时会立即补采。"),
                Some(control),
            ));
        }

        if self.setting_matches("托盘状态 托盘 通知区域 重新连接 tray status") {
            let (desc, retry): (String, bool) = match &self.tray {
                None => ("未启用。关闭窗口将直接退出。".into(), true),
                Some(tray) if tray.available() => (
                    "已连接。单击托盘图标显示主窗口，右键打开托盘菜单。".into(),
                    false,
                ),
                Some(tray) if tray.is_alive() => (
                    "正在连接系统托盘… 程序会自动重试，也可以手动重新连接。".into(),
                    true,
                ),
                Some(_) => ("系统托盘线程不可用。请尝试重新连接。".into(), true),
            };
            let control = retry.then(|| {
                let label = if self.tray.is_some() {
                    "重新连接"
                } else {
                    "启用托盘"
                };
                self.secondary_button(p, "tray-reconnect", Cmd::ReconnectTray, label, cx)
                    .into_any_element()
            });
            cards.push(self.setting_card(
                p,
                stacked,
                "托盘状态",
                self.setting_desc(p, desc),
                control,
            ));
        }
        cards
    }

    fn data_cards(&self, p: Palette, stacked: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = Vec::new();
        if self.setting_matches("实时采样间隔 采样 刷新 频率 interval sampling") {
            let options = prefs::INTERVALS.map(|seconds| {
                (
                    interval_label(seconds),
                    self.prefs.interval == seconds,
                    Cmd::Set(Change::Interval(seconds)),
                )
            });
            let control = self
                .setting_choices(p, "settings-interval", &options, px(330.), cx)
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "实时采样间隔",
                self.setting_desc(
                    p,
                    "前台显示的采样频率，间隔越短越及时、开销也略高。物理页和文件映射仍按需扫描。",
                ),
                Some(control),
            ));
        }

        if self.setting_matches("字节单位 单位 容量 大小 内存 GiB MiB KiB KB MB GB IEC SI units")
        {
            let options = UNIT_CHOICES.map(|(value, label)| {
                (
                    label,
                    self.prefs.units == value,
                    Cmd::Set(Change::Units(value)),
                )
            });
            let control = self
                .setting_choices(p, "settings-units", &options, px(330.), cx)
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "字节单位",
                self.setting_desc(p, "IEC 使用 KiB / MiB / GiB（1024 进位）；传统使用 KB / MB / GB（1024 进位）；SI 使用 KB / MB / GB（1000 进位）。CSV 始终导出原始字节数。"),
                Some(control),
            ));
        }

        if self.setting_matches("定时清理 清理 定时 task timer cleanup") {
            let offline = self.live.is_some();
            let mut desc = if offline {
                "只读快照中不可用。".to_string()
            } else if self.timer.enabled() {
                let remaining = self.timer.remaining().unwrap_or(0);
                format!(
                    "已启用：每 {} 分钟清理一次，下次约 {:02}:{:02} 后执行。",
                    self.timer.minutes,
                    remaining / 60,
                    remaining % 60
                )
            } else {
                "未启用。可设置按固定间隔缩减工作集、写回页面或清空备用列表。定时清理与采样暂停、隐藏到托盘相互独立。".into()
            };
            if let Some(error) = &self.timer.warning {
                desc.push_str(&format!(" {error}"));
            } else if self.timer.enabled() {
                desc.push_str(" 重启后自动恢复。");
            }
            if !self.timer.log.is_empty() && !offline {
                desc.push_str(" 上次结果可在详细信息中查看。");
            }
            let control = if offline {
                None
            } else {
                let mut buttons = row().gap(px(8.)).flex_wrap().justify_end();
                buttons = buttons.child(self.secondary_button(
                    p,
                    "timer-manage",
                    Cmd::Clean(true),
                    if self.timer.enabled() {
                        "管理定时清理"
                    } else {
                        "设置定时清理"
                    },
                    cx,
                ));
                if !self.timer.log.is_empty() {
                    buttons = buttons.child(self.secondary_button(
                        p,
                        "timer-report",
                        Cmd::LastReport,
                        "上次结果",
                        cx,
                    ));
                }
                Some(buttons.into_any_element())
            };
            cards.push(self.setting_card(
                p,
                stacked,
                "定时清理",
                self.setting_desc(p, desc),
                control,
            ));
        }
        cards
    }

    fn shortcut_cards(&self, p: Palette, stacked: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = Vec::new();
        let hotkey_terms = format!(
            "全局快捷键 快捷键 热键 显示 隐藏 hotkey shortcut {}",
            Hotkey::ALL
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>()
                .join(" ")
        );
        if self.setting_matches(&hotkey_terms) {
            let options = Hotkey::ALL.map(|(value, label)| {
                (
                    label,
                    self.prefs.hotkey == value,
                    Cmd::Set(Change::Hotkey(value)),
                )
            });
            let (summary, failed) = self.hotkey_summary();
            let mut control = column()
                .gap(px(8.))
                .when(stacked, |d| d.items_start())
                .when(!stacked, |d| d.items_end())
                .child(self.setting_choices(p, "settings-hotkey", &options, px(340.), cx))
                .child(
                    div()
                        .text_size(model::font_px(12.))
                        .line_height(model::font_px(18.))
                        .text_color(if failed { p.warn } else { p.muted })
                        .child(summary),
                );
            if failed {
                // A failed registration can mean the chord is occupied (retry)
                // or that there is no tray thread to own the hotkey (reconnect).
                if self.tray.as_ref().is_some_and(Tray::is_alive) {
                    control = control.child(self.secondary_button(
                        p,
                        "hotkey-retry",
                        Cmd::RetryHotkey,
                        "重试注册",
                        cx,
                    ));
                } else {
                    control = control.child(self.secondary_button(
                        p,
                        "hotkey-reconnect",
                        Cmd::ReconnectTray,
                        "重新连接托盘",
                        cx,
                    ));
                }
            }
            cards.push(self.setting_card(
                p,
                stacked,
                "全局显示 / 隐藏",
                self.setting_desc(
                    p,
                    "在任意窗口显示或隐藏主窗口。前缀 Ctrl+Alt 的组合可能与其他程序冲突。",
                ),
                Some(control.into_any_element()),
            ));
        }

        if self.setting_matches(
            "快捷键 键盘 按键 快捷键说明 shortcuts keys F5 Ctrl+S Ctrl+O Ctrl+D Ctrl+E Ctrl+C Esc 托盘",
        ) {
            cards.push(self.setting_card_body(
                p,
                "快捷键说明",
                self.setting_desc(p, "当前版本的固定快捷键与托盘操作。设置页中按 Ctrl+F 搜索设置，按 Esc 清空搜索或返回。"),
                self.shortcut_rows(p),
            ));
        }
        cards
    }

    fn permission_cards(&self, p: Palette, stacked: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = Vec::new();
        if self.setting_matches("权限 管理员 标准权限 管理员身份 admin elevation") {
            let (status, detail) = if self.admin {
                (
                    "管理员",
                    "当前以管理员身份运行。完整物理页扫描与系统清理通常可用。",
                )
            } else {
                (
                    "标准权限",
                    "当前为标准权限。进程与系统内存统计可用；完整物理页扫描及系统清理可能被 Windows 拒绝。",
                )
            };
            let control =
                text(status, 13., if self.admin { p.good } else { p.warn }).into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "当前权限",
                self.setting_desc(p, detail),
                Some(control),
            ));
        }

        if !self.admin
            && self.setting_matches("以管理员身份重新启动 管理员 重启 提权 relaunch admin restart")
        {
            let control = if self.settings_confirm == Some(Confirm::Relaunch) {
                Some(
                    div().w(px(340.)).flex_none().child(self.confirm_row(
                        p,
                        "确认后将弹出 Windows UAC 授权窗口，并以管理员身份重新启动 YukiLume。定时清理将自动恢复。基线与已打开的只读快照会丢失。",
                        "确认重启",
                        Cmd::RelaunchAdmin,
                        cx,
                    ))
                    .into_any_element(),
                )
            } else {
                Some(
                    self.secondary_button(
                        p,
                        "relaunch-admin",
                        Cmd::SettingsConfirm(Confirm::Relaunch),
                        "以管理员身份重新启动…",
                        cx,
                    )
                    .into_any_element(),
                )
            };
            cards.push(self.setting_card(
                p,
                stacked,
                "以管理员身份重新启动",
                self.setting_desc(p, "通过 Windows 授权窗口提权并启动新实例。程序不会自动提权；登录启动也始终以当前权限运行。"),
                control,
            ));
        }

        if self.setting_matches("扫描 物理页 文件映射 512 批次 权限 scan physical files")
        {
            cards.push(self.setting_card_body(
                p,
                "扫描行为",
                self.setting_desc(p, "扫描只读取系统元数据，不读取页面内容。"),
                self.bullet_rows(
                    p,
                    &[
                        "物理页和文件映射在首次进入对应视图时扫描，之后按 F5 更新。",
                        "物理页每批显示和导出 512 页，逐页扫描上限为 1 TiB。",
                        "读取完整物理页和清理系统内存通常需要管理员权限；权限不足时程序会显示仍可读取的范围。",
                        "只读快照中的扫描数据来自打开快照时的记录，不能重新扫描。",
                    ],
                ),
            ));
        }
        cards
    }

    fn config_cards(&self, p: Palette, stacked: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = Vec::new();
        if self.setting_matches(
            "软件更新 版本 检测更新 检查更新 启动时自动检查 下载 正式版 update version github",
        ) {
            use update::Status;
            let status = &self.updater.status;
            let available = matches!(status, Status::Available(_));
            let mut controls = row().gap(px(8.)).flex_wrap();
            if !matches!(status, Status::Checking) {
                controls = controls.child(self.secondary_button(
                    p,
                    "check-update",
                    Cmd::CheckUpdate,
                    if matches!(status, Status::Failed(_)) {
                        "重新检查"
                    } else {
                        "检测更新"
                    },
                    cx,
                ));
            }
            controls = controls.child(
                self.secondary_button(
                    p,
                    "open-release",
                    if available {
                        Cmd::ShowUpdate
                    } else {
                        Cmd::OpenRelease
                    },
                    if available {
                        "查看更新"
                    } else {
                        "查看发布页"
                    },
                    cx,
                )
                .when(available, |b| b.text_color(p.accent).border_color(p.accent)),
            );
            let mut body = column().gap(px(10.)).w_full().child(controls);
            if self.updater.browser_failed {
                body = body.child(
                    row()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(text("无法打开浏览器", 12., p.warn))
                        .child(self.secondary_button(
                            p,
                            "copy-release",
                            Cmd::CopyRelease,
                            "复制发布页链接",
                            cx,
                        )),
                );
            }
            body = body.child(
                row()
                    .w_full()
                    .justify_between()
                    .gap(px(8.))
                    .child(self.setting_desc(p, "启动时自动检查更新"))
                    .child(self.setting_toggle(
                        p,
                        "auto-updates",
                        self.prefs.auto_check_updates,
                        Cmd::Set(Change::AutoCheckUpdates(!self.prefs.auto_check_updates)),
                        cx,
                    )),
            );
            cards.push(self.setting_card_body(
                p,
                "软件更新",
                self.setting_desc(
                    p,
                    format!("当前版本 {} · {}", update::CURRENT, status.label()),
                ),
                body,
            ));
        }
        if self
            .setting_matches("配置文件 设置文件 导入 导出 打开文件夹 config import export folder")
        {
            let mut body = column().gap(px(8.)).w_full();
            body = body.child(
                div()
                    .min_w_0()
                    .text_size(model::font_px(12.5))
                    .line_height(model::font_px(19.))
                    .text_color(p.muted)
                    .child(prefs::config_path().display().to_string()),
            );
            if let Some(error) = &self.settings_error {
                body = body.child(
                    div()
                        .text_size(model::font_px(12.5))
                        .line_height(model::font_px(19.))
                        .text_color(p.warn)
                        .child(error.clone()),
                );
            }
            if self.settings_confirm == Some(Confirm::Import) {
                body = body.child(self.confirm_row(
                    p,
                    "导入设置会替换当前可移植设置；本机登录启动状态保持当前值。",
                    "选择文件…",
                    Cmd::ImportSettings,
                    cx,
                ));
            } else {
                body = body.child(
                    row()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(self.secondary_button(
                            p,
                            "config-open",
                            Cmd::OpenConfigFolder,
                            "打开文件夹",
                            cx,
                        ))
                        .child(self.secondary_button(
                            p,
                            "config-export",
                            Cmd::ExportSettings,
                            "导出设置…",
                            cx,
                        ))
                        .child(self.secondary_button(
                            p,
                            "config-import",
                            Cmd::SettingsConfirm(Confirm::Import),
                            "导入设置…",
                            cx,
                        )),
                );
            }
            cards.push(self.setting_card_body(
                p,
                "配置文件",
                self.setting_desc(p, "更改会立即保存到本机。导出文件不包含开机启动等本机状态，也不包含定时清理任务和快照。"),
                body,
            ));
        }

        if self.setting_matches("恢复默认设置 重置 默认 reset defaults") {
            let control = if self.settings_confirm == Some(Confirm::Reset) {
                Some(
                    div().w(px(340.)).flex_none().child(self.confirm_row(
                        p,
                        "将备份原配置、恢复默认设置并移除当前程序的登录启动项。当前定时清理、快照和打开的只读快照不会改变。",
                        "恢复默认",
                        Cmd::ResetSettings,
                        cx,
                    ))
                    .into_any_element(),
                )
            } else {
                Some(
                    self.secondary_button(
                        p,
                        "config-reset",
                        Cmd::SettingsConfirm(Confirm::Reset),
                        "恢复默认设置…",
                        cx,
                    )
                    .text_color(p.warn)
                    .into_any_element(),
                )
            };
            cards.push(self.setting_card(
                p,
                stacked,
                "恢复默认设置",
                self.setting_desc(p, "重置主题、采样、托盘、字体、启动页与快捷键等全部偏好；不会删除快照、CSV 或配置文件备份。"),
                control,
            ));
        }

        if self.setting_matches("诊断 诊断信息 复制 diagnostics support") {
            let control = self
                .secondary_button(
                    p,
                    "copy-diagnostics",
                    Cmd::CopyDiagnostics,
                    "复制诊断信息",
                    cx,
                )
                .into_any_element();
            cards.push(self.setting_card(
                p,
                stacked,
                "诊断信息",
                self.setting_desc(p, "复制版本、权限、采样与托盘状态等摘要，不包含进程名、命令行、快照或文件内容。便于反馈问题时附上。"),
                Some(control),
            ));
        }

        if self.setting_matches("关于 版本 项目 主页 反馈 about version github") {
            let links = row()
                .gap(px(8.))
                .flex_wrap()
                .child(self.secondary_button(
                    p,
                    "link-repo",
                    Cmd::OpenLink(Link::Repo),
                    "GitHub 项目",
                    cx,
                ))
                .child(self.secondary_button(
                    p,
                    "link-issues",
                    Cmd::OpenLink(Link::Issues),
                    "问题反馈",
                    cx,
                ))
                .child(self.secondary_button(
                    p,
                    "link-readme",
                    Cmd::OpenLink(Link::Readme),
                    "使用说明",
                    cx,
                ));
            cards.push(self.setting_card_body(
                p,
                "关于 YukiLume",
                self.setting_desc(
                    p,
                    format!(
                        "版本 {} · Rust / GPUI Kit · Windows 内存分析工具。",
                        env!("CARGO_PKG_VERSION")
                    ),
                ),
                links,
            ));
        }
        cards
    }

    fn section_cards(
        &self,
        section: Section,
        p: Palette,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        match section {
            Section::Appearance => {
                let mut cards = self.appearance_cards(p, stacked, cx);
                cards.extend(self.studio_settings(p, true, cx));
                cards
            }
            Section::Background => self.background_cards(p, stacked, cx),
            Section::Data => {
                let mut cards = self.data_cards(p, stacked, cx);
                cards.extend(self.studio_settings(p, false, cx));
                cards
            }
            Section::Shortcuts => self.shortcut_cards(p, stacked, cx),
            Section::Permissions => self.permission_cards(p, stacked, cx),
            Section::Config => self.config_cards(p, stacked, cx),
        }
    }

    fn settings_search_field(&self, p: Palette) -> Input {
        Input::new(&self.settings_search)
            .cleanable(true)
            .prefix(icon("\u{e721}", 15.).text_color(p.muted))
            .bg(p.card)
            .h(px(33.))
            .rounded(px(6.))
    }

    fn settings_rail(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut rail = column().w(px(190.)).flex_none().gap(px(6.)).pt(px(2.));
        rail = rail.child(self.settings_search_field(p).w_full());
        let current = Section::ALL
            .iter()
            .position(|section| *section == self.settings_section)
            .unwrap_or(0);
        let active = if self.settings_query.trim().is_empty() {
            Some(current)
        } else {
            None
        };
        // A single highlight slides between the fixed-height category rows so
        // the left accent bar and selected surface travel together.
        let indicator = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .w_full()
            .h(px(36.))
            .rounded(px(5.))
            .bg(p.selected)
            .when(active.is_none(), |d| d.opacity(0.0))
            .with_spring(
                "settings-rail-indicator",
                motion::index_spring(active.unwrap_or(current) as f32),
                |this, position| {
                    let position = position.clamp(0.0, (Section::ALL.len() - 1) as f32);
                    this.top(px(position * 42.0))
                },
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(9.))
                    .w(px(3.))
                    .h(px(18.))
                    .rounded(px(2.))
                    .bg(p.accent),
            );
        let mut items = column().relative().w_full().gap(px(6.)).child(indicator);
        for (index, section) in Section::ALL.into_iter().enumerate() {
            let active_item = active == Some(index);
            items = items.child(
                row()
                    .id(("settings-nav", index))
                    .relative()
                    .h(px(36.))
                    .w_full()
                    .rounded(px(5.))
                    .gap(px(10.))
                    .px(px(10.))
                    .cursor_pointer()
                    .when(!active_item, |d| d.hover(move |s| s.bg(p.hover)))
                    .child(icon(section.icon(), 16.).text_color(if active_item {
                        p.accent
                    } else {
                        p.muted
                    }))
                    .child(text(
                        section.title(),
                        13.5,
                        if active_item { p.ink } else { p.muted },
                    ))
                    .on_click(cx.listener(move |a, _, w, cx| {
                        a.command(Cmd::SettingsSection(section), w, cx)
                    })),
            );
        }
        rail.child(items)
    }

    fn settings_chips(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut chips = row().flex_wrap().gap(px(6.)).pb(px(8.));
        for section in Section::ALL {
            let active = self.settings_query.trim().is_empty() && self.settings_section == section;
            chips = chips.child(
                self.btn(
                    section.id(),
                    Cmd::SettingsSection(section),
                    section.icon(),
                    section.title(),
                    "",
                    cx,
                )
                .h(px(31.))
                .when(active, |d| d.bg(p.selected).text_color(p.accent)),
            );
        }
        chips
    }

    fn mini_status(&self, p: Palette) -> Option<Div> {
        let note = if let Some((job, _)) = &self.job {
            format!("{job}…")
        } else if let Some((message, _)) = &self.message {
            message.clone()
        } else if let Some(error) = &self.error {
            error.clone()
        } else if let Some(error) = &self.settings_error {
            error.clone()
        } else {
            return None;
        };
        Some(
            div()
                .flex_none()
                .py(px(7.))
                .child(text(note, 12., p.muted).truncate()),
        )
    }

    pub(super) fn settings_page(&self, s: Size<Pixels>, mini: bool, cx: &mut Context<Self>) -> Div {
        let p = colors(self.dark);
        let narrow_nav = self.collapsed || s.width < px(1040.);
        let nav_w = if narrow_nav { 60. } else { 186. };
        let content_w = if mini { s.width } else { s.width - px(nav_w) };
        let rail = !mini && s.width >= px(1100.);
        let stacked = mini || content_w < px(760.);
        let surface = if self.dark {
            rgb(0x232323)
        } else {
            rgb(0xf9f9f9)
        };
        let has_query = !self.settings_query.trim().is_empty();

        let sections: Vec<Section> = if has_query {
            Section::ALL.to_vec()
        } else {
            vec![self.settings_section]
        };
        let mut groups = Vec::new();
        for section in sections {
            let cards = self.section_cards(section, p, stacked, cx);
            if has_query && cards.is_empty() {
                continue;
            }
            groups.push((section, cards));
        }
        let count: usize = groups.iter().map(|(_, cards)| cards.len()).sum();

        let mut content = column().gap(px(10.)).w_full().pb(px(12.));
        if has_query {
            content = content.child(
                row()
                    .gap(px(8.))
                    .pb(px(2.))
                    .child(bold("搜索结果", 17., p.ink))
                    .child(text(format!("{count} 项设置"), 12.5, p.muted)),
            );
            if count == 0 {
                content = content.child(
                    row().py(px(34.)).w_full().justify_center().child(
                        column()
                            .items_center()
                            .gap(px(10.))
                            .child(text("没有找到匹配的设置", 15., p.muted))
                            .child(self.secondary_button(
                                p,
                                "settings-clear-search",
                                Cmd::ClearSettingsSearch,
                                "清除搜索",
                                cx,
                            )),
                    ),
                );
            }
        }
        for (section, cards) in groups {
            if has_query {
                content = content.child(bold(section.title(), 15., p.ink).pt(px(4.)));
            } else {
                content = content.child(
                    column()
                        .gap(px(3.))
                        .pb(px(4.))
                        .child(bold(section.title(), 19., p.ink))
                        .child(text(section.description(), 12.5, p.muted)),
                );
            }
            for card in cards {
                content = content.child(card);
            }
        }

        // Only category switches animate the card column. Typing in search
        // updates results in place; keyboard-driven data should not move.
        let enter_key = self.settings_section as usize;
        let content = motion::page(("settings-content", enter_key), content);
        let scroll = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .id((
                "settings-scroll",
                self.settings_section as usize + if has_query { 100 } else { 0 },
            ))
            .child(content);

        let back_label = if mini || content_w < px(900.) {
            ""
        } else {
            "返回"
        };
        let mut header = row()
            .h(px(57.))
            .flex_none()
            .gap(px(10.))
            .child(bold("设置", 20., p.ink));
        if rail {
            header = header
                .child(spacer())
                .child(text("更改会自动保存", 12., p.muted));
        } else {
            header = header.child(
                div().flex_1().min_w_0().flex().justify_end().child(
                    div()
                        .w_full()
                        .max_w(px(360.))
                        .child(self.settings_search_field(p).w_full()),
                ),
            );
        }
        header = header.child(self.btn(
            "settings-back",
            Cmd::Close,
            "\u{e72b}",
            back_label,
            "返回上一页  Esc",
            cx,
        ));

        if mini {
            let mut page = column()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(surface)
                .px(px(14.))
                .child(header.h(px(51.)))
                .child(self.settings_chips(p, cx))
                .child(scroll);
            if let Some(status) = self.mini_status(p) {
                page = page.child(status);
            }
            return page;
        }

        let mut body = row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap(px(18.))
            .items_start()
            .w_full();
        if rail {
            body = body.child(self.settings_rail(p, cx));
        }
        body = body.child(column().flex_1().min_w_0().min_h_0().h_full().child(scroll));

        let mut page = column()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(18.))
            .rounded_tl(px(10.))
            .bg(surface)
            .border_l_1()
            .border_t_1()
            .border_color(p.border)
            .child(header);
        if !rail {
            // Narrow desktop windows lose the category rail; keep the same
            // navigation available as horizontal chips (as in the mini view).
            page = page.child(self.settings_chips(p, cx));
        }
        page.child(body).child(self.footer(cx))
    }
}
