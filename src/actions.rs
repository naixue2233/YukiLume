use super::*;
use crate::accent;
use std::sync::mpsc::TryRecvError;

const TRAY_LOST_GRACE: Duration = Duration::from_secs(10);
const LOGIN_TRAY_GRACE: Duration = Duration::from_secs(45);

fn tray_grace(starting: bool, alive: bool) -> Duration {
    if !alive {
        Duration::ZERO
    } else if starting {
        LOGIN_TRAY_GRACE
    } else {
        TRAY_LOST_GRACE
    }
}
/// Two independent clocks drive the UI tick. One is enough in normal use; the
/// second keeps sampling alive if a single timer future is ever lost (for
/// example across a sleep/resume cycle), and both are replaced on recovery.
const TICK_DELAYS_MS: [u64; 2] = [180, 420];

impl Atlas {
    /// Start a fresh pair of tickers. Any older pair notices the changed
    /// generation on its next wake and exits quietly.
    pub(super) fn start_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tick_gen = self.tick_gen.wrapping_add(1);
        let generation = self.tick_gen;
        for delay in TICK_DELAYS_MS {
            cx.spawn_in(window, async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(delay))
                        .await;
                    loop {
                        let result = weak.update_in(cx, |this, w, cx| {
                            if this.tick_gen != generation {
                                return false;
                            }
                            this.tick(w, cx);
                            true
                        });
                        match result {
                            Ok(true) => break,
                            Ok(false) => return,
                            Err(_) => {
                                // A temporarily unavailable window or an app
                                // borrow must not kill the clock for good.
                                // Retry until the view is actually released.
                                if weak.upgrade().is_none() {
                                    return;
                                }
                                cx.background_executor()
                                    .timer(Duration::from_millis(250))
                                    .await;
                            }
                        }
                    }
                }
            })
            .detach();
        }
    }

    /// Heal a stalled ticker when the window becomes active/visible again.
    pub(super) fn ensure_ticker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_dirty {
            self.rebuild();
            cx.notify();
        }
        if self.last_tick.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.start_ticker(window, cx);
        if self.live.is_none() && !self.paused {
            self.sample();
        }
        self.sync_tray(window);
        cx.notify();
    }

    /// The system timer wheel can lose its pending wake across sleep. Always
    /// install a fresh ticker and take a sample as soon as Windows resumes.
    pub(super) fn wake_from_sleep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_ticker(window, cx);
        if self.live.is_none() && !self.paused {
            self.sample();
        }
        self.sync_tray(window);
        cx.notify();
    }

    pub(super) fn note(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), Instant::now() + Duration::from_secs(5)));
    }
    fn tell(&mut self, msg: impl Into<String>) {
        self.report = msg.into();
        self.panel = Some(Panel::Report);
    }
    pub(super) fn tray_ready(&self) -> bool {
        self.tray.as_ref().is_some_and(Tray::available)
    }
    fn tray_status(&self, w: &Window) -> tray::TrayStatus {
        let system = &self.snap.system;
        tray::TrayStatus {
            shown: !self.hidden && tray::shown(w),
            offline: self.live.is_some(),
            busy: self.job.is_some(),
            heavy: self.heavy_view(),
            paused: self.paused,
            interval: self.interval,
            timer: self.timer.remaining(),
            hotkey: self.prefs.hotkey,
            dots: self.prefs.studio.dots,
            percent: if self.prefs.tray_percent && self.live.is_none() && !self.paused {
                native_icons::percentage(system.total, system.available)
            } else {
                None
            },
            tip: tray::tooltip(
                self.live.is_some(),
                self.paused,
                system.total,
                system.available,
            ),
        }
    }
    pub(super) fn sync_tray(&self, w: &Window) {
        if let Some(tray) = &self.tray {
            tray.set_status(self.tray_status(w));
        }
    }
    fn heavy_view(&self) -> bool {
        self.view.files() || self.view.physical()
    }
    fn can_pause(&self) -> bool {
        self.live.is_none() && (!self.heavy_view() || self.paused)
    }
    fn toggle_pause(&mut self) {
        if !self.can_pause() {
            return;
        }
        self.pending_sample = None;
        self.monitor.interrupt();
        self.paused = !self.paused;
        if !self.paused {
            self.sample();
        }
    }
    pub(super) fn show_main(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        tray::visible(w, true);
        w.activate_window();
        let first_show = self.hidden && self.starting_in_tray;
        self.hidden = false;
        self.starting_in_tray = false;
        self.tray_lost = None;
        self.ensure_ticker(w, cx);
        if first_show {
            self.prepare_start();
        }
        if self.live.is_none()
            && !self.paused
            && self.sampled.elapsed() >= Duration::from_secs(self.interval)
        {
            self.sample();
        }
        self.sync_tray(w);
        cx.notify();
    }
    pub(super) fn hide_to_tray(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.tray_ready() {
            self.note("系统托盘不可用，无法隐藏窗口");
            cx.notify();
            return;
        }
        self.panel = None;
        self.interval_open = false;
        self.cancel_pick(w, cx);
        self.hidden = true;
        self.tray_lost = None;
        tray::visible(w, false);
        if self.notifications && !self.hide_notice_shown {
            self.hide_notice_shown = true;
            if let Some(tray) = &self.tray {
                let body = if self.timer.enabled() {
                    "采样和定时清理会继续运行。单击托盘图标恢复窗口，右键可退出。"
                } else {
                    "采样会继续运行。单击托盘图标恢复窗口，右键可退出。"
                };
                tray.notify(tray::Notice::info("YukiLume 仍在后台运行", body));
            }
        }
        self.sync_tray(w);
        cx.notify();
    }
    fn notify_away(&self, w: &Window, notice: tray::Notice) {
        if self.notifications && (self.hidden || !tray::shown(w)) {
            if let Some(tray) = &self.tray {
                tray.notify(notice);
            }
        }
    }
    /// Called by GPUI when the window is about to close. Returning false keeps
    /// the window alive: either it is hidden to the notification area, or the
    /// close-choice dialog is shown and waits for the user.
    pub(super) fn close_requested(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.cancel_pick(w, cx);
        if self.quitting {
            return true;
        }
        if self.panel == Some(Panel::Close) {
            // Keep the outstanding question instead of replacing it.
            return false;
        }
        if !self.tray_ready() {
            // Hiding is impossible without a tray, so close directly.
            self.quitting = true;
            self.timer.cancel();
            return true;
        }
        match self.prefs.close_behavior() {
            prefs::CloseBehavior::Ask => {
                self.close_remember = false;
                self.panel = Some(Panel::Close);
                w.focus(&self.focus, cx);
                cx.notify();
                false
            }
            prefs::CloseBehavior::Hide => {
                self.hide_to_tray(w, cx);
                false
            }
            prefs::CloseBehavior::Exit => {
                self.quitting = true;
                self.timer.cancel();
                true
            }
        }
    }
    pub(super) fn reorder(&mut self) {
        self.order = self
            .data
            .order(&self.query, self.sort, self.exact.as_deref());
        if self.view == View::Processes {
            let marked = |id: &usize| {
                self.prefs
                    .studio
                    .watches
                    .contains_key(&self.data.rows[*id][0].raw().to_lowercase())
            };
            if self.studio.only {
                self.order.retain(marked);
            }
            if !self.prefs.studio.watches.is_empty() {
                self.order.sort_by_key(|id| !marked(id));
            }
            self.counts =
                self.data
                    .filter_processes(&mut self.order, self.prefs.hide_system, self.filter);
        }
        self.groups.refresh(
            &self.data,
            &self.order,
            self.sort,
            self.view == View::Processes && self.prefs.group_processes,
        );
        if let Some(visible) = &mut self.groups.visible
            && !self.prefs.studio.watches.is_empty()
        {
            let headers = &self.groups.headers;
            visible.sort_by_key(|item| {
                let id = match item {
                    insights::Item::Row(id, _) => *id,
                    insights::Item::Header(i) => headers[*i].ids[0],
                };
                !self
                    .prefs
                    .studio
                    .watches
                    .contains_key(&self.data.rows[id][0].raw().to_lowercase())
            });
        }
        if self.selection.is_some_and(|id| !self.order.contains(&id)) {
            self.selection = None;
        }
    }
    /// Runs any work the initial view needs, e.g. a physical/files scan when
    /// the user chose such a view as their startup page.
    pub(super) fn prepare_start(&mut self) {
        if !self.hidden && self.needs_scan() {
            self.refresh();
        }
    }
    pub(super) fn rebuild(&mut self) {
        self.table_dirty = false;
        let selected = self
            .selection
            .and_then(|i| self.data.processes.get(i))
            .map(|p| p.key);
        let animate = self.view == View::Processes
            && self.chart_start.is_some()
            && !self.hidden
            && !self.settings_open;
        let mut old = std::collections::HashMap::new();
        if animate {
            for (pos, &id) in self.order.iter().enumerate() {
                if let Some(proc) = self.data.processes.get(id)
                    && let Some(Cell::Bytes(n)) = self.data.rows[id].get(2)
                {
                    old.insert(proc.key, (pos, *n));
                }
            }
        }
        self.data = Arc::new(Table::build(
            self.view,
            &self.snap,
            self.base.as_deref(),
            self.batch,
        ));
        if self.view == View::Processes {
            self.selection =
                selected.and_then(|key| self.data.processes.iter().position(|p| p.key == key));
        }
        self.reorder();
        self.studio.moves.clear();
        if animate {
            for (pos, &id) in self.order.iter().enumerate() {
                let k = self.data.processes[id].key;
                if let Some(&(prev, v)) = old.get(&k)
                    && let Cell::Bytes(n) = self.data.rows[id][2]
                {
                    self.studio
                        .moves
                        .insert(k, (prev as isize - pos as isize, n.cmp(&v) as i8));
                }
            }
            self.studio.flash = Some(Instant::now());
        }
    }
    pub(super) fn sample(&mut self) {
        if self.pending_sample.is_some() || self.live.is_some() {
            return;
        }
        self.sampled = Instant::now();
        if self.headless {
            self.accept_sample(core::sample(), self.hidden);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending_sample = Some(rx);
        if let Err(e) = std::thread::Builder::new()
            .name("atlas-sample".into())
            .spawn(move || {
                let _ = tx.send(core::sample());
            })
        {
            self.pending_sample = None;
            self.error = Some(e.to_string());
        }
    }

    fn accept_sample(&mut self, result: Result<core::Sample, String>, away: bool) {
        match result {
            Ok(sample) => {
                self.error = None;
                let dt = sample
                    .timestamp_ms
                    .saturating_sub(self.snap.system.timestamp_ms);
                self.chart_start = (!away
                    && dt > 0
                    && dt <= self.interval * 1000 + 1500
                    && self.snap.system.timestamp_ms > 0)
                    .then(Instant::now);
                self.snap.boot_id = core::boot_id();
                self.snap.update(sample);
                self.recent.push(self.snap.system.clone());
                self.record_sample();
                if !self.view.files() && !self.view.physical() {
                    if away {
                        self.table_dirty = true;
                    } else {
                        self.rebuild();
                    }
                }
            }
            Err(e) => {
                self.monitor.interrupt();
                self.error = Some(e);
            }
        }
    }
    pub(super) fn compare_at(&mut self, timestamp: u64, w: &mut Window, cx: &mut Context<Self>) {
        if self.live.is_some() {
            return;
        }
        if let Some(base) = self.recent.find(timestamp) {
            self.base = Some(base);
            self.filter = compare::Filter::All;
            self.navigate(View::Processes, w, cx);
            self.sort = compare::Filter::Growing.sort();
            self.reorder();
        } else {
            self.note("该时间点的进程数据已不可用");
        }
        cx.notify();
    }

    pub(super) fn sort_column(&mut self, i: usize) {
        self.sort = (
            i,
            if self.sort.0 == i {
                !self.sort.1
            } else {
                i > 0
            },
        );
        self.reorder();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    pub(super) fn select_row(
        &mut self,
        id: usize,
        double: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection = Some(id);
        if self.view == View::Processes {
            self.studio.close = None;
            self.details = true;
            w.focus(&self.focus, cx);
            return;
        }
        if !double {
            return;
        }
        match self.view {
            View::Files => {
                let path = self.data.rows.get(id).and_then(|r| r.last()).map(Cell::raw);
                self.navigate(View::Details, w, cx);
                self.exact = path;
                self.reorder();
            }
            View::Ranges => {
                if let Some(p) = &self.snap.physical
                    && let Some(r) = p.data.ranges.get(id)
                {
                    let start = r.start;
                    self.navigate(View::Pages, w, cx);
                    self.goto_address(start, w, cx);
                }
            }
            _ => {
                if let Some(row) = self.data.rows.get(id) {
                    self.tell(
                        row.iter()
                            .zip(&self.data.headers)
                            .map(|(cell, (name, _))| format!("{name}    {}", cell.display()))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
            }
        }
    }
    pub(super) fn copy_row(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.data.rows.get(id) {
            cx.write_to_clipboard(ClipboardItem::new_string(
                row.iter().map(Cell::display).collect::<Vec<_>>().join("\t"),
            ));
            self.selection = Some(id);
            self.note("已复制这一行");
        }
    }
    fn clear_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.query.clear();
        let placeholder = match self.view {
            View::Processes => "搜索进程名或 PID",
            View::Files => "搜索文件名或路径",
            View::Details => "搜索文件、进程或 PID",
            View::Pages => "在当前页搜索地址、用途或状态",
            View::Ranges => "搜索物理范围",
            View::Priority => "搜索优先级",
            _ => "搜索用途",
        };
        self.search.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.set_placeholder(placeholder, w, cx);
        });
    }
    pub(super) fn navigate(&mut self, view: View, w: &mut Window, cx: &mut Context<Self>) {
        self.interval_open = false;
        self.studio.popup = None;
        self.studio.history = false;
        self.studio.time.clear();
        self.studio.only = false;
        self.studio.close = None;
        self.view = view;
        self.details = false;
        self.sort = if view == View::Processes {
            self.filter.sort()
        } else {
            view.sort()
        };
        self.selection = None;
        self.exact = None;
        self.batch = 0;
        self.scroll = UniformListScrollHandle::new();
        self.horizontal = ScrollHandle::new();
        self.clear_search(w, cx);
        w.focus(&self.focus, cx);
        self.rebuild();
        self.pending_scan = false;
        if self.needs_scan() {
            if self.job.is_some() {
                self.pending_scan = true;
            } else {
                self.refresh();
            }
        }
    }
    fn needs_scan(&self) -> bool {
        self.live.is_none()
            && ((self.view.physical() && self.snap.physical.is_none())
                || (self.view.files() && self.snap.files.is_none()))
    }
    pub(super) fn batches(&self) -> usize {
        self.snap
            .physical
            .as_ref()
            .map_or(0, |p| p.data.pages.len().div_ceil(BATCH))
    }
    fn goto_address(&mut self, addr: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self
            .snap
            .physical
            .as_ref()
            .and_then(|p| model::page_at(&p.data, addr).filter(|&i| i < p.data.pages.len()))
        else {
            self.note("地址不在已采集的物理内存范围内");
            return;
        };
        self.clear_search(w, cx);
        self.batch = i / BATCH;
        self.rebuild();
        let row = i % BATCH;
        self.selection = Some(row);
        if let Some(pos) = self.order.iter().position(|&id| id == row) {
            self.scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
    }
    fn worker(&mut self, name: &'static str, job: impl FnOnce() -> TaskResult + Send + 'static) {
        if self.job.is_some() {
            self.note("请等待当前任务完成");
            return;
        }
        let (tx, rx) = mpsc::channel();
        let gate = self.timer.gate.clone();
        match std::thread::Builder::new()
            .name("atlas-worker".into())
            .spawn(move || {
                let result = match gate.lock() {
                    Ok(_guard) => job(),
                    Err(_) => Err("任务中断，请重新启动程序".into()),
                };
                let _ = tx.send(result);
            }) {
            Ok(_) => self.job = Some((name, rx)),
            Err(e) => self.tell(e.to_string()),
        }
    }
    fn refresh(&mut self) {
        if self.live.is_some() {
            return;
        }
        if self.pending_sample.is_none() {
            self.sample();
        }
        if self.view.physical() {
            self.worker("正在读取物理页", || {
                let data = physical::capture()?;
                Ok(Output::Physical(Arc::new(Timed { at: now(), data })))
            });
        } else if self.view.files() {
            self.worker("正在扫描进程映射", || {
                let data = files::scan()?;
                Ok(Output::Files(Arc::new(Timed { at: now(), data })))
            });
        }
    }
    pub(super) fn open(&mut self, path: Option<PathBuf>) {
        self.worker("正在打开快照", move || {
            let Some(p) = path.or_else(|| {
                rfd::FileDialog::new()
                    .add_filter("YukiLume 快照", &["ratlas"])
                    .pick_file()
            }) else {
                return Ok(Output::Cancelled);
            };
            let snap = Snapshot::open(&p).map_err(|e| format!("无法打开快照\n{e}"))?;
            Ok(Output::Opened(snap, p, None))
        });
    }
    pub(super) fn compare_files(&mut self, paths: Option<Vec<PathBuf>>) {
        self.worker("正在对比快照", move || {
            let Some(files) = paths.or_else(|| {
                rfd::FileDialog::new()
                    .set_title("选择两份同一台电脑、同一次开机期间的快照")
                    .add_filter("YukiLume 快照", &["ratlas"])
                    .pick_files()
            }) else {
                return Ok(Output::Cancelled);
            };
            let pair = compare::open_pair(&files)?;
            if pair.verified {
                return Ok(Output::VerifiedPair(pair));
            }
            Ok(Output::Opened(pair.later, pair.path, Some(pair.earlier)))
        });
    }

    pub(super) fn finish(&mut self, result: TaskResult, w: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(Output::Physical(p)) => {
                self.snap.physical = Some(p);
                if self.view.physical() {
                    self.batch = 0;
                    self.selection = None;
                    self.rebuild();
                }
            }
            Ok(Output::Files(f)) => {
                self.snap.files = Some(f);
                if self.view.files() {
                    self.selection = None;
                    self.rebuild();
                }
            }
            Ok(Output::VerifiedPair(pair)) => {
                self.finish(
                    Ok(Output::Opened(pair.later, pair.path, Some(pair.earlier))),
                    w,
                    cx,
                );
                self.note("已核对开机标识，正在对比同次开机的两份快照。定时清理已关闭。");
            }
            Ok(Output::Opened(snap, path, base)) => {
                if let Err(error) = self.timer.disable() {
                    self.timer.warning = Some(error);
                }
                self.monitor.interrupt();
                self.pending_sample = None;
                self.paused = false;
                self.panel = None;
                let old = std::mem::replace(&mut self.snap, snap);
                let prior = self.live.take().map_or(old, |(live, _)| live);
                self.live = Some((prior, path));
                self.base = base;
                self.filter = Default::default();
                self.error = None;
                if self.base.is_some() {
                    self.navigate(View::Processes, w, cx);
                    self.note("正在对比两份快照，定时清理已关闭。请确认两份快照来自同机同次开机。");
                } else {
                    self.navigate(self.view, w, cx);
                    self.note("已打开只读快照，定时清理已关闭");
                }
            }
            Ok(Output::Saved(p)) => self.note(format!("已保存到 {}", p.display())),
            Ok(Output::PaletteSaved) => self.note("配色已导出"),
            Ok(Output::PaletteRead(file)) => self.apply_palette(file, w, cx),
            Ok(Output::SettingsExported(p)) => {
                self.note(format!("设置已导出到 {}", p.display()));
            }
            Ok(Output::SettingsImported(imported)) => self.apply_import(imported, w, cx),
            Ok(Output::Cleaned(result)) => {
                self.sample();
                let failed = result.failed;
                let (title, body) = if failed {
                    ("内存清理未完全成功", timer::failure(&result.report))
                } else {
                    ("内存清理已完成", timer::summary(&result.report))
                };
                self.tell(result.report);
                let notice = if failed {
                    tray::Notice::error(title, body)
                } else {
                    tray::Notice::info(title, body)
                };
                self.notify_away(w, notice);
            }
            Ok(Output::Cancelled) => {}
            Err(e) => {
                self.notify_away(w, tray::Notice::error("YukiLume 后台任务失败", e.clone()));
                self.tell(e);
            }
        }
    }
    pub(super) fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.last_tick = Instant::now();
        self.poll_alert(cx);
        if !self.headless {
            let enabled = self.prefs.auto_check_updates;
            if self.updater.poll(enabled, self.last_tick) {
                cx.notify();
            }
            let ready = !self.hidden
                && !self.quitting
                && self.panel.is_none()
                && self.settings_confirm.is_none()
                && !self.picker.active()
                && self.studio.popup.is_none()
                && w.is_window_active()
                && tray::shown(w);
            if self.updater.take_prompt(enabled, ready) {
                self.command(Cmd::ShowUpdate, w, cx);
            }
        }
        if !self.headless
            && self
                .studio
                .last_bounds
                .is_some_and(|(t, _)| t.elapsed() > Duration::from_millis(240))
        {
            self.studio.last_bounds = None;
            if self.prefs.studio.snap && shell::compact(w.viewport_size()) && !self.hidden {
                tray::snap_mini(w);
            }
        }
        if !self.hidden
            && !self.settings_open
            && self.studio.history
            && tray::shown(w)
            && self
                .studio
                .time
                .play
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(400))
        {
            self.studio.time.play = Some(Instant::now());
            self.time_edit(studio::Edit::Next(1), w, cx);
        }
        if self
            .login_instance
            .as_ref()
            .is_some_and(login::Instance::show_requested)
        {
            self.show_main(w, cx);
        }
        let processes_visible = self.live.is_none()
            && self.view == View::Processes
            && !self.settings_open
            && !self.hidden
            && tray::shown(w);
        if processes_visible {
            self.app_icons.update(&self.snap.system, w, cx);
        }
        if !self.headless {
            let active = processes_visible
                && !self.studio.history
                && (!shell::compact(w.viewport_size()) || self.panel == Some(Panel::ThreadAlert));
            self.thread_watch.update(active, self.last_tick, cx);
        }
        let commands = self.tray.as_ref().map(Tray::take).unwrap_or_default();
        for action in commands {
            match action {
                TrayAction::Show => self.show_main(w, cx),
                TrayAction::Hide => self.hide_to_tray(w, cx),
                TrayAction::Toggle => {
                    if self.hidden || !tray::shown(w) {
                        self.show_main(w, cx);
                    } else if w.is_window_active() {
                        self.hide_to_tray(w, cx);
                    } else {
                        self.show_main(w, cx);
                    }
                }
                TrayAction::Interval(sec) => {
                    self.change_setting(prefs::Change::Interval(sec), w, cx)
                }
                TrayAction::Refresh => self.refresh(),
                TrayAction::TogglePause => self.toggle_pause(),
                TrayAction::Clean => {
                    if self.live.is_none() {
                        self.show_main(w, cx);
                        self.command(Cmd::Clean(false), w, cx);
                    }
                }
                TrayAction::Timer => {
                    if self.live.is_none() {
                        self.show_main(w, cx);
                        self.command(Cmd::Clean(true), w, cx);
                    }
                }
                TrayAction::Exit => {
                    self.quitting = true;
                    self.timer.cancel();
                    w.remove_window();
                    return;
                }
            }
            cx.notify();
        }
        if let Some((_, rx)) = &self.job {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("后台任务意外退出".into())),
            };
            if let Some(result) = result {
                self.job = None;
                let pending = std::mem::take(&mut self.pending_scan);
                self.finish(result, w, cx);
                if pending && self.needs_scan() && self.panel.is_none() {
                    self.refresh();
                }
                cx.notify();
            }
        }
        let event = self.timer.events.as_ref().map(|rx| rx.try_recv());
        if let Some(event) = event {
            match event {
                Ok((deadline, result, log)) => {
                    self.timer.deadline = Some(deadline);
                    self.timer.log = log;
                    let (title, body) = timer::outcome_notice(&result);
                    let notice = if result.failed {
                        tray::Notice::error(title, body)
                    } else if timer::skipped(&result) {
                        tray::Notice::warning(title, body)
                    } else {
                        tray::Notice::info(title, body)
                    };
                    if result.failed {
                        let mut report = format!("定时清理已因错误停止\n\n{}", self.timer.log);
                        if let Err(error) = self.timer.disable() {
                            report.push_str(&format!("\n{error}"));
                        }
                        self.tell(report);
                    } else {
                        self.note("定时任务已结束本轮，可在清理设置中查看结果");
                    }
                    self.notify_away(w, notice);
                    cx.notify();
                }
                Err(TryRecvError::Disconnected) => {
                    let message = self
                        .timer
                        .disable()
                        .err()
                        .unwrap_or_else(|| "定时任务中断，已停止。".into());
                    self.tell(message);
                    self.notify_away(
                        w,
                        tray::Notice::error("定时清理已停止", "定时任务中断，已停止。"),
                    );
                    cx.notify();
                }
                _ => {}
            }
        }
        let remaining = self.timer.remaining();
        if remaining != self.last_second {
            self.last_second = remaining;
            cx.notify();
        }
        if self
            .message
            .as_ref()
            .is_some_and(|(_, t)| Instant::now() >= *t)
        {
            self.message = None;
            cx.notify();
        }
        let away = self.hidden || !tray::shown(w);
        let interval = if away {
            self.prefs.background_secs()
        } else {
            self.interval
        };
        if !away && self.table_dirty {
            self.rebuild();
            cx.notify();
        }
        if let Some(rx) = &self.pending_sample {
            let ready = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("采样任务中断".into())),
            };
            if let Some(result) = ready {
                self.pending_sample = None;
                self.accept_sample(result, away && !self.headless);
                if !away || self.headless {
                    cx.notify();
                }
            }
        }
        if self.live.is_none()
            && !self.paused
            && self.pending_sample.is_none()
            && self.sampled.elapsed() >= Duration::from_secs(interval)
        {
            // At most one periodic query in flight. Pause and
            // opening a capture drop its receiver so stale samples cannot win.
            let (tx, rx) = mpsc::channel();
            self.pending_sample = Some(rx);
            self.sampled = Instant::now();
            cx.background_executor()
                .spawn(async move {
                    let _ = tx.send(core::sample());
                })
                .detach();
        }
        let ready = self.tray_ready();
        self.tray_seen |= ready;
        if ready != self.last_tray_ready {
            self.last_tray_ready = ready;
            cx.notify();
        }
        let hotkey = self.tray.as_ref().map(Tray::hotkey_state);
        if hotkey != self.last_hotkey {
            self.last_hotkey = hotkey;
            cx.notify();
        }
        // If Explorer or the tray thread disappears while the window is
        // hidden, bring the window back rather than leaving no way to reach it.
        if self.hidden && !ready {
            let since = *self.tray_lost.get_or_insert_with(Instant::now);
            let waiting = self.starting_in_tray && !self.tray_seen;
            if since.elapsed()
                >= tray_grace(waiting, self.tray.as_ref().is_some_and(Tray::is_alive))
            {
                self.tray_lost = None;
                self.show_main(w, cx);
                self.note("系统托盘不可用，已恢复窗口");
            }
        } else {
            self.tray_lost = None;
        }
        if !self.headless && self.prefs.accent_mode == prefs::AccentMode::System {
            let system_accent = accent::system();
            if accent::base() != system_accent {
                accent::set_base(system_accent);
                let font = prefs::resolve_font(&self.prefs, &self.fonts).to_string();
                shell::theme(self.dark, &font, cx);
                cx.notify();
            }
        }
        self.sync_tray(w);
    }
    pub(super) fn can_review(&self) -> bool {
        self.live.is_none()
            && self.job.is_none()
            && self.choices.contains(&true)
            && !(self.choices[2] && self.choices[3])
            && (!self.scheduled || (1..=1440).contains(&self.period))
    }
    pub(super) fn command(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Context<Self>) {
        use Cmd::*;
        self.cancel_pick(w, cx);
        match cmd {
            Studio(edit) => self.edit_studio(edit, w, cx),
            Nav(v) => {
                self.settings_open = false;
                self.settings_confirm = None;
                self.navigate(v, w, cx);
            }
            Collapse => {
                let target = if self.collapsed { 60. } else { 186. };
                let from = self
                    .sidebar_motion
                    .as_ref()
                    .map_or(target, |a| a.width(target, w, cx));
                self.sidebar_motion = Some(motion::Sidebar {
                    from,
                    start: Instant::now(),
                });
                self.collapsed = !self.collapsed;
                self.prefs.sidebar_collapsed = self.collapsed;
                self.save_prefs(cx);
            }
            Refresh => self.refresh(),
            Pause => self.toggle_pause(),
            Open => self.open(None),
            Live => {
                if let Some((snap, _)) = self.live.take() {
                    self.snap = snap;
                    self.message = None;
                    self.base = None;
                    self.filter = Default::default();
                    self.paused = false;
                    self.sample();
                    self.navigate(self.view, w, cx);
                }
            }
            Export => {
                if self.table_dirty {
                    self.rebuild();
                }
                let table = self.data.clone();
                let order = self.order.clone();
                let title = self.view.title();
                self.worker("正在导出表格", move || {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .set_file_name(format!("{title}.csv"))
                        .save_file()
                    else {
                        return Ok(Output::Cancelled);
                    };
                    table.export(&order, &path).map_err(|e| e.to_string())?;
                    Ok(Output::Saved(path))
                });
            }
            Save => {
                let snap = self.snap.clone();
                self.worker("正在保存快照", move || {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("YukiLume 快照", &["ratlas"])
                        .set_file_name(format!("RAM-{}.ratlas", snap.system.timestamp_ms))
                        .save_file()
                    else {
                        return Ok(Output::Cancelled);
                    };
                    snap.save(&path).map_err(|e| e.to_string())?;
                    Ok(Output::Saved(path))
                });
            }
            Theme => {
                let next = if self.dark {
                    prefs::ThemePref::Light
                } else {
                    prefs::ThemePref::Dark
                };
                self.change_setting(prefs::Change::Theme(next), w, cx);
            }
            Mini => {
                if w.is_maximized() {
                    w.zoom_window();
                }
                let d = w.viewport_size();
                let mut dims = size(px(1200.), px(756.));
                if let Some(display) = w.display(cx) {
                    let screen = display.bounds().size;
                    dims.width = dims.width.min(screen.width * 0.94);
                    dims.height = dims.height.min(screen.height * 0.90);
                }
                w.resize(if shell::compact(d) {
                    dims
                } else {
                    size(
                        px(448.),
                        px(if self.prefs.studio.slim && self.live.is_none() {
                            310.
                        } else {
                            476.
                        }),
                    )
                });
            }
            Pin => {
                self.pinned = !self.pinned;
                self.prefs.pinned = self.pinned;
                tray::topmost(w, self.pinned);
                self.save_prefs(cx);
            }
            Tray => self.hide_to_tray(w, cx),
            Settings => self.open_settings(w, cx),
            SettingsSection(section) => self.select_settings_section(section, w, cx),
            Set(change) => self.change_setting(change, w, cx),
            TogglePicker => {
                self.picker.expanded = !self.picker.expanded;
                w.focus(&self.focus, cx);
            }
            Favorite => self.toggle_favorite(cx),
            ExportPalette => {
                let palette = swatches::PaletteFile::from_prefs(&self.prefs);
                self.worker("正在导出配色", move || {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("YukiLume 配色", &["json"])
                        .set_file_name("YukiLume-colors.json")
                        .save_file()
                    else {
                        return Ok(Output::Cancelled);
                    };
                    palette.save(&path)?;
                    Ok(Output::PaletteSaved)
                });
            }
            ImportPalette => self.worker("正在导入配色", move || {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("YukiLume 配色", &["json"])
                    .pick_file()
                else {
                    return Ok(Output::Cancelled);
                };
                swatches::PaletteFile::read(&path).map(Output::PaletteRead)
            }),
            ApplyAccent => {
                let raw = self.accent_input.read(cx).value().trim().to_string();
                match accent::parse_hex(&raw) {
                    Some(value) => {
                        self.accent_error = None;
                        self.change_setting(prefs::Change::AccentColor(value), w, cx);
                    }
                    None => {
                        self.accent_error =
                            Some("请输入 #RRGGBB 或 3 位 / 6 位十六进制颜色".into());
                        cx.notify();
                    }
                }
            }
            SettingsConfirm(confirm) => {
                self.settings_confirm = Some(confirm);
                cx.notify();
            }
            SettingsCancel => {
                self.settings_confirm = None;
                cx.notify();
            }
            ClearSettingsSearch => self.clear_settings_query(w, cx),
            OpenFontPicker => self.open_font_picker(w, cx),
            ReconnectTray => {
                self.tray.take();
                self.tray = tray::Tray::spawn();
                self.last_tray_ready = self.tray_ready();
                self.tray_lost = None;
                self.note(if self.tray_ready() {
                    "系统托盘已重新连接"
                } else if self.tray.is_some() {
                    "正在尝试连接系统托盘…"
                } else {
                    "无法启用系统托盘"
                });
            }
            RetryHotkey => {
                if let Some(tray) = &self.tray {
                    tray.resync();
                }
                self.note("正在重试注册全局快捷键");
            }
            RelaunchAdmin => self.relaunch_admin(w, cx),
            ExportSettings => {
                self.settings_confirm = None;
                let prefs = self.prefs.clone();
                self.worker("正在导出设置", move || {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("YukiLume 设置", &["json"])
                        .set_file_name("YukiLume-settings.json")
                        .save_file()
                    else {
                        return Ok(Output::Cancelled);
                    };
                    prefs::export(&prefs, &path)?;
                    Ok(Output::SettingsExported(path))
                });
            }
            ImportSettings => {
                self.settings_confirm = None;
                self.worker("正在导入设置", move || {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("YukiLume 设置", &["json"])
                        .pick_file()
                    else {
                        return Ok(Output::Cancelled);
                    };
                    prefs::import(&path).map(Output::SettingsImported)
                });
            }
            ResetSettings => self.reset_settings(w, cx),
            OpenConfigFolder => {
                let dir = prefs::config_dir();
                let opened = std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("无法创建设置文件夹：{e}"))
                    .and_then(|_| prefs::open_folder(&dir));
                if let Err(e) = opened {
                    self.note(e);
                }
            }
            CopyDiagnostics => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.diagnostics()));
                self.note("已复制诊断信息");
            }
            CheckUpdate => {
                if !self.headless {
                    self.updater.start(true);
                }
            }
            ShowUpdate if matches!(self.updater.status, update::Status::Available(_)) => {
                self.panel = Some(Panel::Update);
                if !self.headless {
                    self.updater.mark_shown();
                }
            }
            ShowThreadAlert if self.has_thread_alerts() => {
                self.panel = Some(Panel::ThreadAlert);
            }
            OpenRelease | UpdateNow => {
                self.updater.browser_failed = prefs::open_url(&self.updater.status.url()).is_err();
                if cmd == UpdateNow && !self.updater.browser_failed {
                    self.panel = None;
                }
            }
            CopyRelease => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.updater.status.url()));
                self.note("已复制发布页链接");
            }
            OpenLink(link) => {
                if let Err(e) = prefs::open_url(link.url()) {
                    self.note(e);
                }
            }
            CloseDetails => {
                self.studio.close = Some(Instant::now());
            }
            GroupProcesses => {
                self.prefs.group_processes = !self.prefs.group_processes;
                self.selection = None;
                self.details = false;
                self.reorder();
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
                self.save_prefs(cx);
            }
            Compare => self.compare_files(None),
            Filter(tab) if self.base.is_some() && self.view == View::Processes => {
                self.filter = tab;
                self.sort = tab.sort();
                self.reorder();
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            Base if self.view == View::Processes => {
                if self.base.is_none()
                    && (self.live.is_some() || self.snap.system.processes.is_empty())
                {
                    self.note("当前无法设置基线，请返回实时并等待进程采集完成");
                    cx.notify();
                    return;
                }
                self.filter = Default::default();
                self.horizontal = ScrollHandle::new();
                self.base = if self.base.is_some() {
                    None
                } else {
                    Some(self.snap.system.clone())
                };
                self.sort = self.view.sort();
                self.rebuild();
            }
            Close => {
                if self.panel == Some(Panel::Update) && !self.headless {
                    self.updater.mark_shown();
                }
                if self.panel.is_some() {
                    self.panel = if self.panel == Some(Panel::Confirm) {
                        Some(Panel::Clean)
                    } else {
                        None
                    };
                } else if self.settings_open {
                    self.settings_open = false;
                    self.settings_confirm = None;
                } else {
                    self.panel = None;
                }
            }
            CloseHide => {
                if self.close_remember {
                    self.change_setting(
                        prefs::Change::CloseBehavior(prefs::CloseBehavior::Hide),
                        w,
                        cx,
                    );
                }
                self.panel = None;
                if self.tray_ready() {
                    self.hide_to_tray(w, cx);
                } else {
                    self.note("系统托盘不可用，无法隐藏窗口");
                    cx.notify();
                }
            }
            CloseExit => {
                if self.close_remember {
                    self.change_setting(
                        prefs::Change::CloseBehavior(prefs::CloseBehavior::Exit),
                        w,
                        cx,
                    );
                }
                self.quitting = true;
                self.timer.cancel();
                w.remove_window();
            }
            ToggleCloseRemember => {
                self.close_remember = !self.close_remember;
                cx.notify();
            }
            Clean(schedule) if self.live.is_none() => {
                let switching = self.scheduled != schedule;
                self.scheduled = schedule;
                if switching || self.panel != Some(Panel::Clean) {
                    self.choices = if schedule && self.timer.minutes > 0 {
                        self.timer.actions
                    } else {
                        [false; 4]
                    };
                    if schedule && self.timer.minutes > 0 {
                        self.period = self.timer.minutes;
                    }
                    self.minutes
                        .update(cx, |s, cx| s.set_value(self.period.to_string(), w, cx));
                }
                self.panel = Some(Panel::Clean);
            }
            Toggle(i) => {
                self.choices[i] = !self.choices[i];
                if self.choices[i] && i >= 2 {
                    self.choices[5 - i] = false;
                }
            }
            Minutes(min) => {
                self.period = min;
                self.minutes
                    .update(cx, |s, cx| s.set_value(min.to_string(), w, cx));
            }
            Review if self.can_review() => self.panel = Some(Panel::Confirm),
            Run if self.panel == Some(Panel::Confirm) && self.can_review() => {
                self.panel = None;
                let choices = self.choices;
                if self.scheduled {
                    if self.headless {
                        return;
                    }
                    if let Err(e) = self.timer.schedule(Arc::new(|| {}), self.period, choices) {
                        self.tell(e);
                    } else {
                        self.note(format!(
                            "每 {} 分钟清理一次，首次将在一个周期后执行",
                            self.period
                        ));
                    }
                } else {
                    self.worker("正在执行内存清理", move || {
                        timer::cleanup(choices).map(Output::Cleaned)
                    });
                }
            }
            Stop => {
                self.panel = None;
                match self.timer.disable() {
                    Ok(()) => self.note("已停止定时清理，重启后保持关闭"),
                    Err(error) => self.tell(error),
                }
            }
            LastReport => self.tell(self.timer.log.clone()),
            Batch(delta) => {
                self.batch = self
                    .batch
                    .saturating_add_signed(delta as isize)
                    .min(self.batches().saturating_sub(1));
                self.selection = None;
                self.rebuild();
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            Jump => {
                let raw = self.address.read(cx).value();
                let value = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
                match u64::from_str_radix(value, 16) {
                    Ok(addr) => self.goto_address(addr, w, cx),
                    Err(_) => self.note("请输入十六进制物理地址，例如 0x100000"),
                }
            }
            ResetFile => {
                self.exact = None;
                self.reorder();
            }
            Info => self.tell(self.context_info()),
            _ => {}
        }
        if self.panel == Some(Panel::Font) {
            self.font_search.update(cx, |s, cx| s.focus(w, cx));
        } else if self.panel.is_some() || cmd == Close {
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod login_tests {
    use super::{Duration, tray_grace};
    #[test]
    fn tray_timeout_is_longer_only_while_waiting_for_explorer() {
        assert_eq!(tray_grace(true, true), Duration::from_secs(45));
        assert_eq!(tray_grace(false, true), Duration::from_secs(10));
        assert_eq!(tray_grace(true, false), Duration::ZERO);
        assert_eq!(tray_grace(false, false), Duration::ZERO);
    }
}
