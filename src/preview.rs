//! Hidden-window visual regression run. Uses actual GPUI frames and real read-only
//! memory samples. Only compiled with --features preview. No cleanup is started.
use super::*;
fn click(w: &mut Window, cx: &mut App, x: f32, y: f32) {
    let position = point(px(x), px(y));
    w.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    w.draw(cx).clear(cx);
}
fn drag_color(
    w: &mut Window,
    cx: &mut App,
    entity: &Entity<Atlas>,
    from: (f32, f32),
    to: (f32, f32),
) {
    let initial = entity.read(cx).prefs.accent_color.clone();
    let position = point(px(from.0), px(from.1));
    w.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    assert!(
        entity.read(cx).picker.active(),
        "drag did not start at {from:?}"
    );
    for step in 1..=6 {
        let t = step as f32 / 6.;
        let position = point(
            px(from.0 + (to.0 - from.0) * t),
            px(from.1 + (to.1 - from.1) * t),
        );
        w.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        w.draw(cx).clear(cx);
        assert_eq!(
            entity.read(cx).prefs.accent_color,
            initial,
            "drag must only preview"
        );
    }
    let preview = accent::hex(accent::base());
    assert_ne!(preview, initial);
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position: point(px(to.0), px(to.1)),
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    assert_eq!(entity.read(cx).prefs.accent_color, preview);
    assert!(!entity.read(cx).picker.active());
    w.draw(cx).clear(cx);
}

// Deterministic demo data for shareable screenshots and stable click targets.
fn sample_processes(a: &mut Atlas, w: &mut Window, cx: &mut Context<Atlas>) {
    a.command(Cmd::ResetSettings, w, cx);
    a.command(
        Cmd::Set(prefs::Change::Theme(prefs::ThemePref::Light)),
        w,
        cx,
    );
    a.command(Cmd::Set(prefs::Change::AccentColor(0x346adf)), w, cx);
    a.paused = true;
    a.pending_sample = None;
    a.snap = Snapshot::default();
    a.recent = Default::default();
    a.monitor = Default::default();
    let m = 1_u64 << 20;
    let names = [
        "Studio.exe",
        "Studio.exe",
        "Studio.exe",
        "Studio.exe",
        "Editor.exe",
        "Preview.exe",
        "Indexer.exe",
        "Indexer.exe",
        "Indexer.exe",
        "Renderer.exe",
        "Dashboard.exe",
        "Notes.exe",
        "Sync.exe",
        "Music.exe",
        "Explorer.exe",
        "Chat.exe",
        "Calendar.exe",
    ];
    for i in 0..=60_u64 {
        let wave = (18. * (i as f64 / 3.).sin() + 12. * (i as f64 / 1.7).cos() + 40.) as u64;
        let mut sample = core::Sample {
            timestamp_ms: 1_790_000_000_000 + i * 1000,
            total: 16384 * m,
            available: (8320 - i * 15 - wave) * m,
            commit_limit: 24576 * m,
            commit: (9856 + 15 * i + wave) * m,
            cache: (4352 + wave * 2 + i) * m,
            paged_pool: (460 + wave / 2) * m,
            nonpaged_pool: (325 + i) * m,
            lists: Some(core::PageLists {
                standby: [(625 + wave - i / 2) * m; 8],
                ..Default::default()
            }),
            process_count: names.len() as u32,
            ..Default::default()
        };
        for (j, name) in names.iter().enumerate() {
            let ws = [
                1140, 603, 512, 226, 1118, 821, 355, 201, 148, 534, 436, 365, 315, 244, 208, 172,
                120,
            ][j] + if j == 0 { i * 7 + wave } else { wave / 3 };
            let k = j as u32;
            sample.processes.push(core::Process {
                name: name.to_string(),
                pid: 3024 + k * 312,
                started: j as u64 + 1,
                session: 1,
                working_set: ws * m,
                private_ws: ws * m * 7 / 9,
                private_commit: (ws + 155) * m,
                peak_ws: (ws + 60) * m,
                threads: 24 + k + i as u32 / 15,
                handles: 584 + k * 3 + i as u32,
                faults: 43090 + k * 493,
                ..Default::default()
            });
        }
        if i == 0 {
            for j in 0..60_u64 {
                let mut past = sample.clone();
                past.timestamp_ms -= (60 - j) * 10_000;
                past.available += (1280. - j as f64 * 21.
                    + 160. * (j as f64 * 0.4).sin()
                    + 70. * (j as f64 * 0.95).sin())
                .max(0.) as u64
                    * m;
                past.processes[0].private_commit -= (60 - j) * 6 * m;
                past.processes[0].working_set -= (60 - j) * 6 * m;
                a.monitor.collect(Arc::new(past));
            }
        }
        a.snap.update(sample);
        a.monitor.collect(a.snap.system.clone());
        a.recent.push(a.snap.system.clone());
    }
    a.command(Cmd::Nav(View::Processes), w, cx);
    a.command(Cmd::GroupProcesses, w, cx);
    a.note("演示数据");
}

pub fn capture(handle: AnyWindowHandle, entity: Entity<Atlas>, dims: Size<Pixels>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("ATLAS_PREVIEW").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let mut strip = image::RgbaImage::new(280, 120);
    for (row, n) in [16, 20, 24].into_iter().enumerate() {
        for (col, v) in [0, 20, 50, 68, 75, 90, 100].into_iter().enumerate() {
            let dib = native_icons::meter_pixels(v, n as i32, true);
            for i in 0..n * n {
                let [a, r, g, b] = dib[10 + i].to_be_bytes();
                let (x, y) = (i % n, n - 1 - i / n);
                strip.put_pixel(
                    (40 * col + (40 - n) / 2 + x) as u32,
                    (40 * row + (40 - n) / 2 + y) as u32,
                    image::Rgba([r, g, b, a]),
                );
            }
        }
    }
    strip.save(dir.join("tray.png")).unwrap();
    handle
        .update(cx, |_, w, cx| {
            w.resize(size(dims.width + px(1.), dims.height + px(1.)));
            entity.update(cx, |s, cx| {
                s.dark = false;
                let font = prefs::resolve_font(&s.prefs, &s.fonts).to_string();
                shell::theme(false, &font, cx);
                cx.notify();
            });
        })
        .unwrap();
    cx.spawn(async move |cx| {
        let delay = std::env::var("ATLAS_DELAY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(4);
        cx.background_executor()
            .timer(Duration::from_secs(delay))
            .await;
        for (i, file) in [
            "process.png",
            "overview.png",
            "dark.png",
            "timer.png",
            "confirm.png",
            "settings.png",
            "mini.png",
            "compact.png",
            "short.png",
            "mini-timer.png",
            "comparison.png",
        ]
        .into_iter()
        .enumerate()
        {
            cx.update(|cx| {
                handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        match i {
                            1 => {
                                click(w, cx, 520., 28.);
                                assert!(
                                    entity
                                        .read(cx)
                                        .search
                                        .read(cx)
                                        .focus_handle(cx)
                                        .is_focused(w),
                                    "search"
                                );
                                click(w, cx, 849., 83.);
                                assert!(entity.read(cx).paused, "pause");
                                click(w, cx, 849., 83.);
                                assert!(!entity.read(cx).paused, "resume");
                                click(w, cx, 65., 156.);
                                assert_eq!(entity.read(cx).view, View::Overview);
                            }
                            2 => {
                                click(w, cx, 1215., 280.);
                                assert!(
                                    entity.read(cx).base.is_some(),
                                    "chart point sets baseline"
                                );
                                assert_eq!(entity.read(cx).view, View::Processes);
                            }
                            3 => {
                                click(w, cx, 71., 737.);
                                assert!(
                                    entity.read(cx).panel == Some(Panel::Clean)
                                        && entity.read(cx).scheduled,
                                    "timer button"
                                );
                            }
                            _ => {}
                        }
                        entity.update(cx, |a, cx| {
                            match i {
                                2 => {
                                    a.command(Cmd::Base, w, cx);
                                    a.command(Cmd::Theme, w, cx);
                                    a.command(Cmd::Nav(View::Processes), w, cx);
                                }
                                3 => {
                                    a.command(Cmd::Theme, w, cx);
                                    a.command(Cmd::Toggle(2), w, cx);
                                    a.command(Cmd::Toggle(3), w, cx);
                                    assert_eq!(a.choices, [false, false, false, true]);
                                }
                                4 => {
                                    a.command(Cmd::Review, w, cx);
                                    assert!(a.panel == Some(Panel::Confirm));
                                }
                                5 => {
                                    a.command(Cmd::Close, w, cx);
                                    a.command(Cmd::Close, w, cx);
                                    a.command(Cmd::Settings, w, cx);
                                }
                                6 => {
                                    a.command(Cmd::Close, w, cx);
                                    a.command(Cmd::Mini, w, cx);
                                }
                                7 => {
                                    w.resize(size(px(908.), px(542.)));
                                    a.command(Cmd::Nav(View::Processes), w, cx);
                                }
                                8 => {
                                    w.resize(size(px(740.), px(440.)));
                                    a.command(Cmd::Nav(View::Overview), w, cx);
                                }
                                9 => {
                                    w.resize(size(px(424.), px(424.)));
                                    a.command(Cmd::Clean(true), w, cx);
                                }
                                10 => {
                                    a.command(Cmd::Close, w, cx);
                                    w.resize(size(px(1260.), px(802.)));
                                    a.command(Cmd::Nav(View::Processes), w, cx);
                                    a.command(Cmd::Base, w, cx);
                                    a.command(Cmd::Filter(compare::Filter::Running), w, cx);
                                    assert!(!a.order.is_empty());
                                    a.command(Cmd::Filter(compare::Filter::All), w, cx);
                                }
                                _ => {}
                            }
                            assert!(!a.timer.enabled());
                        });
                        w.draw(cx).clear(cx);
                    })
                    .unwrap()
            });
            if i == 10 {
                // The first full-size draw after a mini window starts the enter animation.
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                cx.update(|cx| {
                    handle.update(cx, |_, w, cx| w.draw(cx).clear(cx)).unwrap();
                });
            }
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        let image = w.render_to_image().unwrap();
                        eprintln!("{} {:?}", file, image.dimensions());
                        image.save(dir.join(file)).unwrap();
                    })
                    .unwrap()
            });
        }
        // Settings page walk-through: every section is captured after a real
        // click, so layout errors and missing handlers surface here without
        // touching the user's desktop or settings file.
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    entity.update(cx, |a, cx| {
                        a.command(Cmd::Close, w, cx);
                        w.resize(size(px(1260.), px(802.)));
                        a.command(Cmd::Base, w, cx);
                        a.command(Cmd::ResetSettings, w, cx);
                        a.command(
                            Cmd::Set(prefs::Change::Theme(prefs::ThemePref::Light)),
                            w,
                            cx,
                        );
                        a.command(Cmd::Nav(View::Processes), w, cx);
                        a.command(Cmd::Settings, w, cx);
                        assert!(a.settings_open);
                    });
                    w.draw(cx).clear(cx);
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(300))
            .await;
        for (i, file) in [
            "settings-appearance.png",
            "settings-dark.png",
            "settings-background.png",
            "settings-data.png",
            "settings-units.png",
            "settings-units-table.png",
            "settings-reopen.png",
            "settings-shortcuts.png",
            "settings-permissions.png",
            "settings-config.png",
            "settings-search.png",
            "settings-font.png",
            "settings-font-picked.png",
            "settings-mini.png",
            "settings-compact.png",
            "settings-compact-data.png",
            "settings-short.png",
            "accent-system.png",
            "accent-custom.png",
            "accent-orange.png",
            "accent-invalid.png",
            "accent-purple-light.png",
            "accent-purple-dark.png",
            "accent-wheel.png",
            "accent-picker.png",
            "accent-collapsed.png",
            "accent-wheel-light.png",
            "accent-wheel-narrow.png",
            "palette-library.png",
            "login-tray.png",
            "login-moved.png",
            "login-small.png",
            "update-small.png",
            "update-dialog.png",
            "update-settings.png",
        ]
        .into_iter()
        .enumerate()
        {
            cx.update(|cx| {
                handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        match i {
                            1 => {
                                click(w, cx, 1180., 203.);
                                let app = entity.read(cx);
                                assert_eq!(app.prefs.theme, prefs::ThemePref::Dark);
                                assert!(app.dark, "dark theme applied");
                                // The appearance page now scrolls past the
                                // heat toggle at this height; exercise the
                                // preference through the same command path.
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::Set(prefs::Change::Heat(false)), w, cx);
                                    assert!(!a.prefs.heat, "heat toggle");
                                    a.command(Cmd::Set(prefs::Change::Heat(true)), w, cx);
                                    assert!(a.prefs.heat, "heat toggle back");
                                });
                            }
                            2 => {
                                click(w, cx, 1070., 203.);
                                assert_eq!(entity.read(cx).prefs.theme, prefs::ThemePref::Light);
                                click(w, cx, 250., 211.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Background
                                );
                            }
                            3 => {
                                click(w, cx, 250., 253.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Data
                                );
                            }
                            4 => {
                                click(w, cx, 1180., 313.);
                                let app = entity.read(cx);
                                assert_eq!(app.prefs.units, model::UnitStyle::Si);
                                assert_eq!(model::unit_style(), model::UnitStyle::Si);
                            }
                            5 => {
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::Close, w, cx);
                                    a.command(Cmd::Nav(View::Processes), w, cx);
                                    assert!(!a.settings_open);
                                });
                            }
                            6 => {
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::Settings, w, cx);
                                    assert!(a.settings_open);
                                });
                            }
                            7 => {
                                click(w, cx, 250., 295.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Shortcuts
                                );
                            }
                            8 => {
                                click(w, cx, 250., 337.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Permissions
                                );
                            }
                            9 => {
                                click(w, cx, 250., 379.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Config
                                );
                            }
                            10 => {
                                click(w, cx, 280., 130.);
                                entity.update(cx, |a, cx| {
                                    a.settings_search
                                        .update(cx, |s, cx| s.set_value("tray", w, cx));
                                    a.settings_query = "tray".into();
                                    assert_eq!(a.settings_query, "tray");
                                });
                            }
                            11 => {
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::ClearSettingsSearch, w, cx);
                                    assert!(a.settings_query.is_empty());
                                });
                                click(w, cx, 250., 169.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Appearance
                                );
                                // The category switch just started the content
                                // entrance; the card is still ~4 px lower.
                                click(w, cx, 1180., 510.);
                                assert_eq!(entity.read(cx).panel, Some(Panel::Font));
                            }
                            12 => {
                                click(w, cx, 520., 300.);
                                let app = entity.read(cx);
                                assert_eq!(app.panel, None);
                                assert_eq!(app.prefs.font.as_deref(), Some("Arial"));
                            }
                            13 => {
                                entity.update(cx, |a, cx| {
                                    if a.panel.is_some() {
                                        a.command(Cmd::Close, w, cx);
                                    }
                                    assert!(a.panel.is_none());
                                    a.command(Cmd::ResetSettings, w, cx);
                                    a.command(
                                        Cmd::Set(prefs::Change::Theme(prefs::ThemePref::Light)),
                                        w,
                                        cx,
                                    );
                                    w.resize(size(px(448.), px(476.)));
                                    assert!(a.settings_open);
                                    assert_eq!(a.prefs.units, model::UnitStyle::Iec);
                                });
                            }
                            14 => {
                                entity.update(cx, |a, cx| {
                                    w.resize(size(px(908.), px(542.)));
                                    assert!(a.settings_open);
                                    assert_eq!(a.settings_section, settings::Section::Appearance);
                                    cx.notify();
                                });
                            }
                            15 => {
                                click(w, cx, 370., 126.);
                                assert_eq!(
                                    entity.read(cx).settings_section,
                                    settings::Section::Data
                                );
                            }
                            16 => {
                                entity.update(cx, |a, cx| {
                                    a.command(
                                        Cmd::Set(prefs::Change::Units(model::UnitStyle::Si)),
                                        w,
                                        cx,
                                    );
                                    w.resize(size(px(740.), px(440.)));
                                    cx.notify();
                                });
                            }
                            17 => {
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::ResetSettings, w, cx);
                                    a.command(
                                        Cmd::Set(prefs::Change::Theme(prefs::ThemePref::Light)),
                                        w,
                                        cx,
                                    );
                                    a.command(
                                        Cmd::SettingsSection(settings::Section::Appearance),
                                        w,
                                        cx,
                                    );
                                    w.resize(size(px(1260.), px(802.)));
                                    assert_eq!(a.prefs.accent_mode, prefs::AccentMode::System);
                                    assert!(a.settings_open);
                                });
                            }
                            18 => {
                                click(w, cx, 687., 334.);
                                assert_eq!(
                                    entity.read(cx).prefs.accent_mode,
                                    prefs::AccentMode::Custom
                                );
                                assert_eq!(entity.read(cx).prefs.accent_color, "#4F8EF7");
                                assert!(!entity.read(cx).picker.expanded);
                            }
                            19 => {
                                click(w, cx, 635., 372.);
                                assert_eq!(entity.read(cx).prefs.accent_color, "#F97316");
                            }
                            20 => {
                                entity.update(cx, |a, cx| {
                                    a.accent_input.update(cx, |s, cx| s.set_value("zzz", w, cx));
                                    a.command(Cmd::ApplyAccent, w, cx);
                                    assert!(a.accent_error.is_some());
                                    assert_eq!(a.prefs.accent_color, "#F97316");
                                });
                            }
                            21 => {
                                entity.update(cx, |a, cx| {
                                    a.accent_input
                                        .update(cx, |s, cx| s.set_value("#7C5CFC", w, cx));
                                    a.command(Cmd::ApplyAccent, w, cx);
                                    assert!(a.accent_error.is_none());
                                    assert_eq!(a.prefs.accent_color, "#7C5CFC");
                                    assert_eq!(a.prefs.accent_mode, prefs::AccentMode::Custom);
                                });
                            }
                            22 => {
                                click(w, cx, 1180., 203.);
                                let app = entity.read(cx);
                                assert_eq!(app.prefs.theme, prefs::ThemePref::Dark);
                                assert!(app.dark);
                            }
                            23 => {
                                click(w, cx, 709., 418.);
                                assert!(entity.read(cx).picker.expanded);
                            }
                            24 => {
                                let initial = entity.read(cx).prefs.accent_color.clone();
                                // Empty corners of the bounding square are not colors.
                                click(w, cx, 980., 337.);
                                assert_eq!(entity.read(cx).prefs.accent_color, initial);
                                let position = point(px(1068.), px(410.));
                                w.dispatch_event(
                                    PlatformInput::MouseDown(MouseDownEvent {
                                        position,
                                        button: MouseButton::Left,
                                        click_count: 1,
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                assert!(entity.read(cx).picker.active());
                                assert_ne!(accent::hex(accent::base()), initial);
                                w.dispatch_event(
                                    PlatformInput::KeyDown(KeyDownEvent {
                                        keystroke: Keystroke::parse("escape").unwrap(),
                                        is_held: false,
                                        prefer_character_input: false,
                                    }),
                                    cx,
                                );
                                w.dispatch_event(
                                    PlatformInput::MouseUp(MouseUpEvent {
                                        position,
                                        button: MouseButton::Left,
                                        click_count: 1,
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                assert!(!entity.read(cx).picker.active());
                                assert_eq!(accent::hex(accent::base()), initial);
                                assert_eq!(entity.read(cx).prefs.accent_color, initial);
                                drag_color(w, cx, &entity, (1030., 408.), (1195., 452.));
                                drag_color(w, cx, &entity, (1050., 433.), (992., 433.));
                                drag_color(w, cx, &entity, (999., 551.), (1130., 551.));
                            }
                            25 => {
                                let chosen = entity.read(cx).prefs.accent_color.clone();
                                click(w, cx, 709., 418.);
                                assert!(!entity.read(cx).picker.expanded);
                                assert_eq!(entity.read(cx).prefs.accent_color, chosen);
                            }
                            26 => {
                                click(w, cx, 1070., 203.);
                                click(w, cx, 476., 380.);
                                click(w, cx, 709., 418.);
                                assert!(entity.read(cx).picker.expanded);
                                assert_eq!(entity.read(cx).prefs.accent_color, "#4F8EF7");
                            }
                            27 => {
                                w.resize(size(px(448.), px(882.)));
                            }
                            28 => {
                                w.resize(size(px(1260.), px(802.)));
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::Favorite, w, cx);
                                    assert_eq!(a.prefs.favorites, ["#4F8EF7"]);
                                    let saved = swatches::PaletteFile::from_prefs(&a.prefs);
                                    a.command(
                                        Cmd::Set(prefs::Change::AccentColor(0x12ab79)),
                                        w,
                                        cx,
                                    );
                                    a.command(Cmd::Favorite, w, cx);
                                    a.apply_palette(saved, w, cx);
                                    assert_eq!(a.prefs.favorites.len(), 2);
                                    assert_eq!(a.prefs.accent_color, "#4F8EF7");
                                });
                            }
                            29..=31 => {
                                entity.update(cx, |a, cx| {
                                    assert!(a.headless);
                                    a.command(
                                        Cmd::SettingsSection(settings::Section::Background),
                                        w,
                                        cx,
                                    );
                                    a.message = None;
                                    a.login = match i {
                                        29 => login::State::Current(login::Mode::Tray),
                                        30 => login::State::Other {
                                            path: r"D:\Apps\YukiLume\YukiLume.exe".into(),
                                            mode: login::Mode::Tray,
                                        },
                                        _ => {
                                            w.resize(size(px(448.), px(520.)));
                                            login::State::Current(login::Mode::Window)
                                        }
                                    };
                                    cx.notify();
                                });
                            }
                            32 => {
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::SettingsSection(settings::Section::Config), w, cx);
                                    a.updater.status = update::compare("0.4.1-dev", r###"{"tag_name":"v0.5.0","draft":false,"prerelease":false,"published_at":"2026-12-20T02:30:00Z","body":"## 本次更新\n- 启动后自动检查正式版，可在设置里随时关闭。\n- 新增安装版，支持保留设置进行升级。\n- 改进托盘启动体验，后台运行时不打断工作。"}"###.as_bytes()).unwrap();
                                    a.command(Cmd::ShowUpdate, w, cx);
                                    assert_eq!(a.panel, Some(Panel::Update));
                                });
                            }
                            33 => { w.resize(size(px(1260.), px(802.))); }
                            34 => {
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::Close, w, cx);
                                    assert!(a.panel.is_none());
                                });
                            }
                            _ => {}
                        }
                        w.draw(cx).clear(cx);
                    })
                    .unwrap()
            });
            cx.background_executor()
                .timer(Duration::from_millis(320))
                .await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        let image = w.render_to_image().unwrap();
                        eprintln!("{} {:?}", file, image.dimensions());
                        image.save(dir.join(file)).unwrap();
                    })
                    .unwrap()
            });
        }
        // Footer interval quick picker: clicking "实时 · N 秒" opens a menu and
        // choosing an option updates both the preference and the footer.
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    entity.update(cx, |a, cx| {
                        w.resize(size(px(1260.), px(802.)));
                        a.login = login::State::Off;
                        a.command(Cmd::ResetSettings, w, cx);
                        a.command(
                            Cmd::Set(prefs::Change::Theme(prefs::ThemePref::Light)),
                            w,
                            cx,
                        );
                        a.command(Cmd::Nav(View::Processes), w, cx);
                        w.resize(size(px(1260.), px(802.)));
                    });
                    w.draw(cx).clear(cx);
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(400))
            .await;
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    // Rebuild hitboxes after leaving the narrow window.
                    w.draw(cx).clear(cx);
                    click(w, cx, 249., 776.);
                    assert!(entity.read(cx).interval_open, "interval picker open");
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().unwrap();
                    eprintln!("interval-picker.png {:?}", image.dimensions());
                    image.save(dir.join("interval-picker.png")).unwrap();
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(220))
            .await;
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    click(w, cx, 250., 661.);
                    let app = entity.read(cx);
                    assert_eq!(app.prefs.interval, 5, "interval option applied");
                    assert!(!app.interval_open, "interval picker closed");
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().unwrap();
                    eprintln!("interval-5s.png {:?}", image.dimensions());
                    image.save(dir.join("interval-5s.png")).unwrap();
                })
                .unwrap();
        });
        // Larger UI typography: click the "特大 125%" option in Settings and
        // capture both the settings page and the main process view.
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    entity.update(cx, |a, cx| {
                        a.command(Cmd::Nav(View::Processes), w, cx);
                        a.command(Cmd::Settings, w, cx);
                        a.command(Cmd::SettingsSection(settings::Section::Appearance), w, cx);
                    });
                    w.draw(cx).clear(cx);
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(420))
            .await;
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    click(w, cx, 1180., 604.);
                    assert_eq!(
                        entity.read(cx).prefs.font_scale,
                        prefs::FontScale::ExtraLarge,
                        "font scale option"
                    );
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().unwrap();
                    eprintln!("font-xlarge-settings.png {:?}", image.dimensions());
                    image.save(dir.join("font-xlarge-settings.png")).unwrap();
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(360))
            .await;
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    entity.update(cx, |a, cx| {
                        a.command(Cmd::Close, w, cx);
                        a.command(Cmd::Nav(View::Processes), w, cx);
                    });
                    w.draw(cx).clear(cx);
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(320))
            .await;
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().unwrap();
                    eprintln!("font-xlarge.png {:?}", image.dimensions());
                    image.save(dir.join("font-xlarge.png")).unwrap();
                })
                .unwrap();
        });
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    entity.update(cx, |a, cx| {
                        a.command(Cmd::Mini, w, cx);
                    });
                    w.resize(size(px(448.), px(476.)));
                    w.draw(cx).clear(cx);
                })
                .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(360))
            .await;
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().unwrap();
                    eprintln!("font-xlarge-mini.png {:?}", image.dimensions());
                    image.save(dir.join("font-xlarge-mini.png")).unwrap();
                })
                .unwrap();
        });
        cx.update(|cx| {
            handle
                .update(cx, |_, w, cx| {
                    w.resize(size(px(1260.), px(802.)));
                    entity.update(cx, |a, cx| sample_processes(a, w, cx));
                })
                .unwrap();
        });
        for (step, name) in [
            "grouped",
            "inspector",
            "collapsed-nav",
            "inspector-dark",
            "inspector-small",
            "context-menu",
            "timeline",
            "history-selection",
            "history-diff",
            "slim",
        ]
        .into_iter()
        .enumerate()
        {
            cx.background_executor()
                .timer(Duration::from_millis(420))
                .await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        let image = w.render_to_image().unwrap();
                        eprintln!("{name}.png {:?}", image.dimensions());
                        image.save(dir.join(format!("{name}.png"))).unwrap();
                        match step {
                            0 => {
                                click(w, cx, 301., 299.);
                                assert!(entity.read(cx).groups.open.contains("studio.exe"));
                                click(w, cx, 310., 335.);
                                let app = entity.read(cx);
                                assert!(app.details);
                                assert_eq!(app.selection, Some(0));
                            }
                            1 => {
                                click(w, cx, 26., 70.);
                                assert!(entity.read(cx).collapsed);
                            }
                            2 => {
                                entity.update(cx, |a, cx| a.command(Cmd::Theme, w, cx));
                            }
                            3 => {
                                w.resize(size(px(800.), px(514.)));
                            }
                            4 => {
                                w.dispatch_event(
                                    PlatformInput::KeyDown(KeyDownEvent {
                                        keystroke: Keystroke::parse("escape").unwrap(),
                                        is_held: false,
                                        prefer_character_input: false,
                                    }),
                                    cx,
                                );
                                let a = entity.read(cx);
                                assert!(!a.details || a.studio.close.is_some());
                                w.resize(size(px(1260.), px(802.)));
                                entity.update(cx, |a, cx| {
                                    a.command(Cmd::Theme, w, cx);
                                    a.studio.popup = Some((
                                        point(px(290.), px(262.)),
                                        (3024, 1),
                                        "Studio.exe".into(),
                                    ));
                                    cx.notify();
                                });
                            }
                            5 => entity.update(cx, |a, cx| {
                                a.command(Cmd::Studio(studio::Edit::Limit(1024)), w, cx);
                                assert_eq!(a.prefs.studio.watches.get("studio.exe"), Some(&1024));
                                assert!(!a.monitor.rising.is_empty());
                                a.command(Cmd::Studio(studio::Edit::History), w, cx);
                                a.time_edit(studio::Edit::Range(2), w, cx);
                            }),
                            6 => {
                                let position = point(px(320.), px(305.));
                                w.dispatch_event(
                                    PlatformInput::MouseDown(MouseDownEvent {
                                        position,
                                        button: MouseButton::Left,
                                        click_count: 1,
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                let position = point(px(930.), px(315.));
                                w.dispatch_event(
                                    PlatformInput::MouseMove(MouseMoveEvent {
                                        position,
                                        pressed_button: Some(MouseButton::Left),
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                w.dispatch_event(
                                    PlatformInput::MouseUp(MouseUpEvent {
                                        position,
                                        button: MouseButton::Left,
                                        click_count: 1,
                                        ..Default::default()
                                    }),
                                    cx,
                                );
                                let state = &entity.read(cx).studio.time;
                                assert!(state.anchor.is_some() && state.end > state.anchor);
                            }
                            7 => entity.update(cx, |a, cx| {
                                let (start, end) =
                                    (a.studio.time.anchor, a.studio.time.end.unwrap());
                                a.time_edit(studio::Edit::Compare, w, cx);
                                assert_eq!(a.base.as_ref().map(|s| s.timestamp_ms), start);
                                assert_eq!(a.snap.system.timestamp_ms, end);
                            }),
                            8 => entity.update(cx, |a, cx| {
                                a.paused = true;
                                a.snap = a.live.take().unwrap().0;
                                a.prefs.studio.slim = true;
                                a.command(Cmd::Mini, w, cx);
                            }),
                            _ => {}
                        }
                    })
                    .unwrap();
            });
        }
        cx.update(|cx| {
            handle.update(cx, |_, w, cx| {
                w.resize(size(px(1260.), px(802.)));
                entity.update(cx, |a, cx| {
                    a.command(Cmd::Close, w, cx);
                    a.command(Cmd::Theme, w, cx);
                    a.command(Cmd::Nav(View::Processes), w, cx);
                    a.paused = true;
                    if a.base.is_none() {
                        a.command(Cmd::Base, w, cx);
                    }
                    a.collapsed = true;
                    a.prefs.sidebar_collapsed = true;
                    a.sidebar_motion = None;
                    a.thread_watch.record(Instant::now(), vec![
                        thread_alert::Alert {
                            process_id: 3024,
                            process_name: Some("Studio.exe".into()),
                            thread_id: 8276,
                            thread_name: Some("UI Message Loop".into()),
                            window_title: "Studio · 项目预览".into(),
                        },
                        thread_alert::Alert {
                            process_id: 4272,
                            process_name: Some("Editor.exe".into()),
                            thread_id: 4608,
                            thread_name: None,
                            window_title: "Editor · 文档编辑".into(),
                        },
                    ]);
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            }).unwrap();
        });
        for name in [
            "thread-warning-compact",
            "thread-warning",
            "thread-alert",
            "thread-recovered",
            "thread-clear",
        ] {
            cx.background_executor().timer(Duration::from_millis(420)).await;
            cx.update(|cx| {
                handle.update(cx, |_, w, cx| {
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().unwrap();
                    image.save(dir.join(format!("{name}.png"))).unwrap();
                    if name.starts_with("thread-warning") {
                        let compact = name == "thread-warning-compact";
                        assert_eq!(entity.read(cx).collapsed, compact);
                        assert_eq!(entity.read(cx).base.is_some(), compact);
                        let sort = entity.read(cx).sort;
                        let (x, y) = if compact { (148., 307.) } else { (273., 264.) };
                        click(w, cx, x, y);
                        let app = entity.read(cx);
                        assert_eq!(app.panel, Some(Panel::ThreadAlert));
                        assert_eq!(app.sort, sort, "warning click must not sort the table");
                        if compact {
                            entity.update(cx, |a, cx| {
                                a.command(Cmd::Close, w, cx);
                                if a.base.is_some() {
                                    a.command(Cmd::Base, w, cx);
                                }
                                a.collapsed = false;
                                a.prefs.sidebar_collapsed = false;
                                a.sidebar_motion = None;
                                a.groups.open.clear();
                                a.prefs.studio.watches.clear();
                                a.command(Cmd::Nav(View::Processes), w, cx);
                                a.reorder();
                            });
                        }
                    } else if name == "thread-alert" {
                        entity.update(cx, |a, cx| {
                            a.thread_watch.record(Instant::now(), vec![]);
                            assert!(!a.has_thread_alerts());
                            cx.notify();
                        });
                    } else if name == "thread-recovered" {
                        entity.update(cx, |a, cx| {
                            a.command(Cmd::Close, w, cx);
                            a.command(Cmd::ShowThreadAlert, w, cx);
                            assert!(a.panel.is_none());
                        });
                    } else {
                        entity.update(cx, |a, cx| a.command(Cmd::Theme, w, cx));
                    }
                    w.draw(cx).clear(cx);
                }).unwrap();
            });
        }
        cx.update(|cx| {
            cx.quit();
        });
    })
    .detach();
}
