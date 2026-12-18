use super::*;
use std::sync::mpsc::TryRecvError;

impl Atlas {
    fn note(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), Instant::now() + Duration::from_secs(5)));
    }
    fn tell(&mut self, msg: impl Into<String>) {
        self.report = msg.into();
        self.panel = Some(Panel::Report);
    }
    pub(super) fn reorder(&mut self) {
        self.order = self
            .data
            .order(&self.query, self.sort, self.exact.as_deref());
        if self.selection.is_some_and(|id| !self.order.contains(&id)) {
            self.selection = None;
        }
    }
    fn rebuild(&mut self) {
        self.data = Arc::new(Table::build(
            self.view,
            &self.snap,
            self.base.as_deref(),
            self.batch,
        ));
        self.reorder();
    }
    pub(super) fn sample(&mut self) {
        if self.live.is_some() {
            return;
        }
        self.sampled = Instant::now();
        match core::sample() {
            Ok(sample) => {
                self.error = None;
                if self.view == View::Processes {
                    self.selection = self
                        .selection
                        .and_then(|i| self.snap.system.processes.get(i))
                        .and_then(|old| {
                            sample
                                .processes
                                .iter()
                                .position(|p| p.pid == old.pid && p.started == old.started)
                        });
                }
                self.snap.update(sample);
                if !self.view.files() && !self.view.physical() {
                    self.rebuild();
                }
            }
            Err(e) => self.error = Some(e),
        }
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
    fn navigate(&mut self, view: View, w: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        self.sort = view.sort();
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
        self.sample();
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
                    .add_filter("RAM Atlas 快照", &["ratlas"])
                    .pick_file()
            }) else {
                return Ok(Output::Cancelled);
            };
            let snap = Snapshot::open(&p).map_err(|e| format!("无法打开快照\n{e}"))?;
            Ok(Output::Opened(snap, p))
        });
    }
    fn finish(&mut self, result: TaskResult, w: &mut Window, cx: &mut Context<Self>) {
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
            Ok(Output::Opened(snap, path)) => {
                self.timer.cancel();
                self.panel = None;
                let old = std::mem::replace(&mut self.snap, snap);
                let prior = self.live.take().map_or(old, |(live, _)| live);
                self.live = Some((prior, path));
                self.base = None;
                self.error = None;
                self.navigate(self.view, w, cx);
                self.note("已打开只读快照，定时清理已关闭");
            }
            Ok(Output::Saved(p)) => self.note(format!("已保存到 {}", p.display())),
            Ok(Output::Cleaned(result)) => {
                self.sample();
                self.tell(result.report);
            }
            Ok(Output::Cancelled) => {}
            Err(e) => self.tell(e),
        }
    }
    pub(super) fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tray) = &self.tray {
            for action in tray.take() {
                match action {
                    TrayAction::Show => {
                        tray::visible(w, true);
                        w.activate_window();
                    }
                    TrayAction::Refresh => self.sample(),
                    TrayAction::TogglePause => {
                        if self.live.is_none() {
                            self.paused = !self.paused;
                        }
                    }
                    TrayAction::Exit => {
                        self.timer.cancel();
                        w.remove_window();
                        return;
                    }
                }
                cx.notify();
            }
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
        if let Some(rx) = &self.timer.events {
            match rx.try_recv() {
                Ok((deadline, result)) => {
                    self.timer.deadline = Some(deadline);
                    self.timer.log = timer::timer_log(&result);
                    if result.failed {
                        self.timer.cancel();
                        self.tell(format!("定时清理已因错误停止\n\n{}", self.timer.log));
                    } else {
                        self.note("定时任务已结束本轮，可在清理设置中查看结果");
                    }
                    cx.notify();
                }
                Err(TryRecvError::Disconnected) => {
                    self.timer.cancel();
                    self.tell("定时任务中断，已停止。");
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
        if self.live.is_none()
            && !self.paused
            && self.sampled.elapsed() >= Duration::from_secs(self.interval)
        {
            self.sample();
            cx.notify();
        }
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
        match cmd {
            Nav(v) => self.navigate(v, w, cx),
            Collapse => self.collapsed = !self.collapsed,
            Refresh => self.refresh(),
            Pause if self.live.is_none() => {
                self.paused = !self.paused;
                if !self.paused {
                    self.sample();
                }
            }
            Open => self.open(None),
            Live => {
                if let Some((snap, _)) = self.live.take() {
                    self.snap = snap;
                    self.message = None;
                    self.base = None;
                    self.sample();
                    self.navigate(self.view, w, cx);
                }
            }
            Export => {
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
                        .add_filter("RAM Atlas 快照", &["ratlas"])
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
                self.dark = !self.dark;
                shell::theme(self.dark, cx);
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
                    size(px(448.), px(476.))
                });
            }
            Pin => {
                self.pinned = !self.pinned;
                tray::topmost(w, self.pinned);
            }
            Tray if self.tray.is_some() => {
                self.panel = None;
                tray::visible(w, false);
            }
            Base => {
                self.base = if self.base.is_some() {
                    None
                } else {
                    Some(self.snap.system.clone())
                };
                self.sort = self.view.sort();
                self.rebuild();
            }
            Settings => self.panel = Some(Panel::Settings),
            Close => {
                self.panel = if self.panel == Some(Panel::Confirm) {
                    Some(Panel::Clean)
                } else {
                    None
                }
            }
            Clean(schedule) if self.live.is_none() => {
                self.scheduled = schedule;
                if self.panel != Some(Panel::Clean) {
                    self.choices = if schedule && self.timer.enabled() {
                        self.timer.actions
                    } else {
                        [false; 4]
                    };
                    if schedule && self.timer.enabled() {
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
            Interval(seconds) => self.interval = seconds,
            Review if self.can_review() => self.panel = Some(Panel::Confirm),
            Run if self.panel == Some(Panel::Confirm) && self.can_review() => {
                self.panel = None;
                let choices = self.choices;
                if self.scheduled {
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
                self.timer.cancel();
                self.panel = None;
                self.note("已停止定时清理");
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
        if self.panel.is_some() || cmd == Close {
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }
}
