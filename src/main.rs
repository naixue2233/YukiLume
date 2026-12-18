#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod core;
mod files;
mod graphs;
mod grid;
mod icons;
mod maintenance;
mod modal;
mod model;
mod physical;
#[cfg(feature = "preview")]
mod preview;
#[cfg(test)]
mod roundtrip;
mod shell;
mod snapshot;
mod timer;
mod tray;

use gpui_kit::{
    component::{
        ThemeMode, TitleBar,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use maintenance::Action as CleanOp;
use model::{BATCH, Cell, Table, View, number, size as bytes};
use snapshot::{Snapshot, Timed, local_time, now};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};
use tray::{Tray, TrayAction};

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Settings,
    Clean,
    Confirm,
    Report,
}
#[derive(Clone, Copy, PartialEq)]
enum Cmd {
    Nav(View),
    Collapse,
    Refresh,
    Pause,
    Export,
    Save,
    Open,
    Live,
    Theme,
    Mini,
    Pin,
    Tray,
    Base,
    Clean(bool),
    Settings,
    Close,
    Toggle(usize),
    Minutes(u32),
    Interval(u64),
    Review,
    Run,
    Stop,
    Batch(i32),
    Jump,
    ResetFile,
    LastReport,
    Info,
}

enum Output {
    Physical(Arc<Timed<physical::Physical>>),
    Files(Arc<Timed<files::FileScan>>),
    Opened(Snapshot, PathBuf),
    Cleaned(timer::Outcome),
    Saved(PathBuf),
    Cancelled,
}
type TaskResult = Result<Output, String>;

struct Atlas {
    logo: Arc<gpui_kit::Image>,
    dark: bool,
    collapsed: bool,
    pinned: bool,
    admin: bool,
    tray: Option<Tray>,
    focus: FocusHandle,
    search: Entity<InputState>,
    minutes: Entity<InputState>,
    address: Entity<InputState>,
    view: View,
    data: Arc<Table>,
    order: Vec<usize>,
    sort: (usize, bool),
    selection: Option<usize>,
    scroll: UniformListScrollHandle,
    horizontal: ScrollHandle,
    batch: usize,
    query: String,
    exact: Option<String>,
    snap: Snapshot,
    base: Option<Arc<core::Sample>>,
    live: Option<(Snapshot, PathBuf)>,
    paused: bool,
    interval: u64,
    sampled: Instant,
    job: Option<(&'static str, Receiver<TaskResult>)>,
    pending_scan: bool,
    message: Option<(String, Instant)>,
    error: Option<String>,
    panel: Option<Panel>,
    scheduled: bool,
    choices: [bool; 4],
    period: u32,
    timer: timer::Timer,
    last_second: Option<u64>,
    report: String,
}
impl Atlas {
    fn new(window: &mut Window, cx: &mut Context<Self>, preview: bool) -> Self {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        shell::theme(dark, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        window.set_window_title("RAM Atlas");
        tray::icon(window);
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索进程名或 PID")
                .clean_on_escape()
        });
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("物理地址  0x…"));
        let minutes = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(|s, _| s.len() <= 4 && s.bytes().all(|n| n.is_ascii_digit()))
        });
        minutes.update(cx, |s, cx| s.set_value("15", window, cx));
        cx.subscribe(&search, |this, field, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.query = field.read(cx).value().to_string();
                this.reorder();
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&minutes, |this, field, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.period = field.read(cx).value().trim().parse().unwrap_or_default();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&address, window, |this, _, ev: &InputEvent, w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.command(Cmd::Jump, w, cx);
            }
        })
        .detach();
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                if weak.update_in(cx, |this, w, cx| this.tick(w, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let view = View::Processes;
        let mut atlas = Self {
            logo: Arc::new(gpui_kit::Image::from_bytes(
                ImageFormat::Ico,
                include_bytes!(concat!(env!("OUT_DIR"), "/atlas.ico")).to_vec(),
            )),
            dark,
            collapsed: false,
            pinned: false,
            admin: core::elevated(),
            tray: if preview { None } else { Tray::spawn() },
            focus,
            search,
            minutes,
            address,
            view,
            data: Arc::default(),
            order: Vec::new(),
            sort: view.sort(),
            selection: None,
            scroll: UniformListScrollHandle::new(),
            horizontal: ScrollHandle::new(),
            batch: 0,
            query: String::new(),
            exact: None,
            snap: Snapshot::default(),
            base: None,
            live: None,
            paused: false,
            interval: 1,
            sampled: Instant::now(),
            job: None,
            pending_scan: false,
            message: None,
            error: None,
            panel: None,
            scheduled: false,
            choices: [false; 4],
            period: 15,
            timer: timer::Timer::default(),
            last_second: None,
            report: String::new(),
        };
        atlas.sample();
        atlas
    }
}
fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            icons::detect(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let check = std::env::args_os().nth(1).is_some_and(|s| s == "--check");
            let preview = cfg!(feature = "preview") && std::env::var_os("ATLAS_PREVIEW").is_some();
            let mut dims = size(px(1260.), px(802.));
            if !preview && let Some(d) = cx.primary_display() {
                let screen = d.bounds().size;
                dims.width = dims.width.min(screen.width * 0.94);
                dims.height = dims.height.min(screen.height * 0.90);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, dims, cx))),
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                window_min_size: Some(size(px(424.), px(424.))),
                show: !preview && !check,
                focus: !preview && !check,
                ..TitleBar::window_options()
            };
            let result = gpui_kit::open_window(options, cx, |w, cx| {
                cx.new(|cx| Atlas::new(w, cx, preview || check))
            });
            match result {
                Ok((_handle, _entity)) => {
                    if check {
                        let ready = _handle
                            .update(cx, |_, w, cx| {
                                w.draw(cx).clear(cx);
                                let app = _entity.read(cx);
                                app.snap.system.total > 0
                                    && !app.data.rows.is_empty()
                                    && !app.timer.enabled()
                            })
                            .unwrap_or(false);
                        if !ready {
                            std::process::exit(2);
                        }
                        cx.quit();
                        return;
                    }
                    #[cfg(feature = "preview")]
                    if preview {
                        preview::capture(_handle, _entity, dims, cx);
                    }
                }
                Err(e) => {
                    if check {
                        std::process::exit(1);
                    }
                    rfd::MessageDialog::new()
                        .set_title("RAM Atlas")
                        .set_level(rfd::MessageLevel::Error)
                        .set_description(format!("无法创建 GPUI 窗口，请检查图形驱动。\n{e:#}"))
                        .show();
                    cx.quit();
                }
            }
        });
}
