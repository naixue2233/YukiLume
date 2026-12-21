#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accent;
mod actions;
mod compare;
mod core;
mod files;
mod graphs;
mod grid;
mod icons;
mod insights;
mod login;
mod maintenance;
mod modal;
mod model;
mod monitor;
mod motion;
mod native_icons;
mod physical;
mod picker;
mod prefs;
#[cfg(feature = "preview")]
mod preview;
#[cfg(test)]
mod roundtrip;
mod settings;
mod shell;
mod snapshot;
mod studio;
mod swatches;
mod thread_alert;
mod timeline;
mod timer;
mod tray;
mod update;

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
use prefs::Prefs;
use snapshot::{Snapshot, Timed, local_time, now};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};
use tray::{HotkeyState, Tray, TrayAction};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Panel {
    Clean,
    Confirm,
    Report,
    Font,
    Update,
    ThreadAlert,
    Close,
}
#[derive(Clone, Copy, PartialEq)]
enum Cmd {
    Studio(studio::Edit),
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
    Settings,
    SettingsSection(settings::Section),
    Set(prefs::Change),
    ApplyAccent,
    TogglePicker,
    Favorite,
    ImportPalette,
    ExportPalette,
    GroupProcesses,
    CloseDetails,
    SettingsConfirm(settings::Confirm),
    SettingsCancel,
    ClearSettingsSearch,
    OpenFontPicker,
    ReconnectTray,
    RetryHotkey,
    RelaunchAdmin,
    ExportSettings,
    ImportSettings,
    ResetSettings,
    OpenConfigFolder,
    CopyDiagnostics,
    CheckUpdate,
    ShowUpdate,
    ShowThreadAlert,
    UpdateNow,
    OpenRelease,
    CopyRelease,
    OpenLink(prefs::Link),
    Base,
    Compare,
    Filter(compare::Filter),
    Clean(bool),
    Close,
    CloseHide,
    CloseExit,
    ToggleCloseRemember,
    Toggle(usize),
    Minutes(u32),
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
    VerifiedPair(compare::Pair),
    Opened(Snapshot, PathBuf, Option<Arc<core::Sample>>),
    Cleaned(timer::Outcome),
    Saved(PathBuf),
    SettingsExported(PathBuf),
    SettingsImported(Prefs),
    PaletteRead(swatches::PaletteFile),
    PaletteSaved,
    Cancelled,
}
type TaskResult = Result<Output, String>;

struct Atlas {
    logo: Arc<gpui_kit::Image>,
    dark: bool,
    collapsed: bool,
    sidebar_motion: Option<motion::Sidebar>,
    reveal: Option<motion::Reveal>,
    chart_start: Option<Instant>,
    pinned: bool,
    admin: bool,
    tray: Option<Tray>,
    prefs: Prefs,
    login: login::State,
    login_warning: Option<String>,
    login_instance: Option<login::Instance>,
    starting_in_tray: bool,
    tray_seen: bool,
    fonts: Vec<String>,
    system_dark: bool,
    headless: bool,
    settings_open: bool,
    settings_section: settings::Section,
    settings_query: String,
    settings_search: Entity<InputState>,
    settings_confirm: Option<settings::Confirm>,
    settings_error: Option<String>,
    font_search: Entity<InputState>,
    font_query: String,
    accent_input: Entity<InputState>,
    picker: picker::Picker,
    accent_error: Option<String>,
    last_hotkey: Option<HotkeyState>,
    hidden: bool,
    close_remember: bool,
    updater: update::State,
    thread_watch: thread_alert::Watch,
    notifications: bool,
    hide_notice_shown: bool,
    quitting: bool,
    last_tray_ready: bool,
    tray_lost: Option<Instant>,
    focus: FocusHandle,
    search: Entity<InputState>,
    minutes: Entity<InputState>,
    address: Entity<InputState>,
    view: View,
    data: Arc<Table>,
    order: Vec<usize>,
    groups: insights::Groups,
    app_icons: native_icons::Icons,
    details: bool,
    sort: (usize, bool),
    selection: Option<usize>,
    scroll: UniformListScrollHandle,
    horizontal: ScrollHandle,
    batch: usize,
    query: String,
    exact: Option<String>,
    snap: Snapshot,
    base: Option<Arc<core::Sample>>,
    filter: compare::Filter,
    counts: [usize; 5],
    live: Option<(Snapshot, PathBuf)>,
    paused: bool,
    interval: u64,
    sampled: Instant,
    pending_sample: Option<Receiver<Result<core::Sample, String>>>,
    table_dirty: bool,
    recent: compare::Recent,
    monitor: monitor::Monitor,
    studio: studio::Studio,
    tick_gen: u64,
    last_tick: Instant,
    interval_open: bool,
    dpi_scale: f32,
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
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        headless: bool,
        start_hidden: bool,
        login_instance: Option<login::Instance>,
    ) -> Self {
        let (mut prefs, settings_error) = if headless {
            (Prefs::default(), None)
        } else {
            match prefs::load() {
                Ok(prefs) => (prefs, None),
                Err(e) => (Prefs::default(), Some(e)),
            }
        };
        prefs.sanitize();
        let system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let dark = match prefs.theme {
            prefs::ThemePref::System => system_dark,
            prefs::ThemePref::Light => false,
            prefs::ThemePref::Dark => true,
        };
        let installed_fonts = cx.text_system().all_font_names();
        let fonts = prefs::font_choices(&installed_fonts);
        model::set_font_scale(prefs.font_scale.percent());
        window.set_rem_size(px(16. * model::font_scale()));
        accent::set_base(prefs.accent_base());
        shell::theme(dark, prefs::resolve_font(&prefs, &fonts), cx);
        model::set_unit_style(prefs.units);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        window.set_window_title("YukiLume");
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
        let settings_search = cx.new(|cx| {
            // Escape is handled by the root key handler in settings mode so
            // the first press clears the query and the next one returns to
            // the previous page (rather than being swallowed by the input).
            InputState::new(window, cx).placeholder("搜索设置")
        });
        let font_search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索字体"));
        let accent_input = cx.new(|cx| InputState::new(window, cx).placeholder("#4F8EF7"));
        minutes.update(cx, |s, cx| s.set_value("15", window, cx));
        accent_input.update(cx, |s, cx| {
            s.set_value(prefs.accent_color.clone(), window, cx)
        });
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
        cx.subscribe(&settings_search, |this, field, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.settings_query = field.read(cx).value().to_string();
                this.settings_confirm = None;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&font_search, |this, field, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.font_query = field.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(
            &accent_input,
            window,
            |this, _, ev: &InputEvent, w, cx| match ev {
                InputEvent::Change => this.accent_error = None,
                InputEvent::PressEnter { .. } => this.command(Cmd::ApplyAccent, w, cx),
                _ => {}
            },
        )
        .detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            let system_dark = matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            );
            this.system_dark = system_dark;
            if this.prefs.theme == prefs::ThemePref::System && this.dark != system_dark {
                this.dark = system_dark;
                shell::theme(
                    system_dark,
                    prefs::resolve_font(&this.prefs, &this.fonts),
                    cx,
                );
                cx.notify();
            }
        })
        .detach();
        let view = prefs.start_view;
        let tray = if headless { None } else { Tray::spawn() };
        let last_tray_ready = tray.as_ref().is_some_and(Tray::available);
        let collapsed = prefs.sidebar_collapsed;
        let pinned = prefs.pinned;
        let interval = prefs.interval;
        let notifications = prefs.notify;
        let mut atlas = Self {
            logo: Arc::new(gpui_kit::Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/yuki.png").to_vec(),
            )),
            dark,
            collapsed,
            pinned,
            sidebar_motion: None,
            reveal: None,
            chart_start: None,
            admin: core::elevated(),
            tray,
            picker: picker::Picker::new(&prefs.accent_color),
            prefs,
            fonts,
            system_dark,
            headless,
            settings_open: false,
            settings_section: settings::Section::default(),
            settings_query: String::new(),
            settings_search,
            settings_confirm: None,
            settings_error,
            font_search,
            font_query: String::new(),
            accent_input,
            accent_error: None,
            last_hotkey: None,
            hidden: start_hidden,
            starting_in_tray: start_hidden,
            tray_seen: last_tray_ready,
            login: login::State::default(),
            login_warning: None,
            login_instance,
            close_remember: false,
            updater: update::State::default(),
            thread_watch: Default::default(),
            notifications,
            hide_notice_shown: false,
            quitting: false,
            last_tray_ready,
            tray_lost: None,
            focus,
            search,
            minutes,
            address,
            view,
            data: Arc::default(),
            order: Vec::new(),
            groups: Default::default(),
            app_icons: Default::default(),
            details: false,
            sort: view.sort(),
            selection: None,
            scroll: UniformListScrollHandle::new(),
            horizontal: ScrollHandle::new(),
            batch: 0,
            query: String::new(),
            exact: None,
            snap: Snapshot::default(),
            base: None,
            filter: Default::default(),
            counts: [0; 5],
            live: None,
            paused: false,
            interval,
            sampled: Instant::now(),
            pending_sample: None,
            table_dirty: false,
            recent: Default::default(),
            monitor: Default::default(),
            studio: Default::default(),
            tick_gen: 0,
            last_tick: Instant::now(),
            interval_open: false,
            dpi_scale: window.scale_factor(),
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
        if !headless {
            atlas.timer.restore();
            if atlas.timer.warning.is_some() {
                atlas.note("定时清理未恢复，请查看「设置 → 数据与采样」。");
            }
        }
        atlas.sample();
        atlas.prepare_start();
        atlas.sync_tray(window);
        atlas.start_ticker(window, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.ensure_ticker(window, cx);
                if this.settings_open {
                    this.refresh_login(cx);
                }
            } else {
                this.cancel_pick(window, cx);
            }
        })
        .detach();
        cx.observe_window_visibility(window, |this, visibility, window, cx| {
            if visibility.is_visible() {
                this.ensure_ticker(window, cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, _| {
            this.dpi_scale = window.scale_factor();
            if this.prefs.studio.snap && !this.headless && shell::compact(window.viewport_size()) {
                this.studio.last_bounds = Some((Instant::now(), true));
            }
        })
        .detach();
        if pinned {
            tray::topmost(window, true);
        }
        atlas
    }
}
fn main() {
    // Per-Monitor V2 DPI awareness: Windows display scaling (125%, 150%, ...)
    // scales the GPUI window natively and keeps text/icons sharp. GPUI handles
    // WM_DPICHANGED so moving between monitors with different scales rescales.
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let check = args.iter().any(|arg| arg == "--check");
    let start_hidden = args.iter().any(|arg| arg == "--hidden");
    let preview = cfg!(feature = "preview") && std::env::var_os("ATLAS_PREVIEW").is_some();
    let hidden = !check && !preview && start_hidden;
    let automatic = start_hidden || args.iter().any(|arg| arg == "--login");
    if args.len() == 1 && args[0] == "--migrate-startup" {
        std::process::exit(if login::migrate(true).is_ok() { 0 } else { 3 });
    }
    let login_warning = if !check && !preview && (automatic || args.is_empty()) {
        login::migrate(false).err()
    } else {
        None
    };
    let login_instance = if !check && !preview && (automatic || args.is_empty()) {
        match login::Instance::start(automatic) {
            Ok(instance) => instance,
            Err(()) => return, // The session already has an automatic launch.
        }
    } else {
        None
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::component::set_locale("zh-CN");
            icons::detect(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let mut dims = size(px(1260.), px(802.));
            if !preview && let Some(d) = cx.primary_display() {
                let screen = d.bounds().size;
                dims.width = dims.width.min(screen.width * 0.94);
                dims.height = dims.height.min(screen.height * 0.90);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, dims, cx))),
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                window_min_size: Some(size(px(424.), px(310.))),
                show: !preview && !check && !hidden,
                focus: !preview && !check && !hidden,
                ..TitleBar::window_options()
            };
            let result = gpui_kit::open_window(options, cx, |w, cx| {
                cx.new(|cx| {
                    let mut app = Atlas::new(w, cx, preview || check, hidden, login_instance);
                    app.login_warning = login_warning;
                    app
                })
            });
            match result {
                Ok((_handle, _entity)) => {
                    if !check && !preview {
                        // Let the close button hide to the tray instead of
                        // quitting. Tray Exit removes the window directly and
                        // bypasses this callback.
                        let weak = _entity.downgrade();
                        let _ = _handle.update(cx, |_, window, cx| {
                            window.on_window_should_close(cx, move |w, cx| {
                                weak.upgrade().is_none_or(|view| {
                                    view.update(cx, |atlas, cx| atlas.close_requested(w, cx))
                                })
                            });
                        });
                        // A pending platform timer can be lost across sleep;
                        // install a fresh ticker as soon as Windows resumes.
                        let wake_view = _entity.downgrade();
                        let wake_handle = _handle;
                        cx.on_system_wake(move |cx| {
                            let _ = wake_handle.update(cx, |_, window, cx| {
                                let _ = wake_view.update(cx, |atlas, cx| {
                                    atlas.wake_from_sleep(window, cx);
                                });
                            });
                        })
                        .detach();
                    }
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
                        .set_title("YukiLume")
                        .set_level(rfd::MessageLevel::Error)
                        .set_description(format!("无法创建 GPUI 窗口，请检查图形驱动。\n{e:#}"))
                        .show();
                    cx.quit();
                }
            }
        });
}
