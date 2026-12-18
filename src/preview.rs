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
pub fn capture(handle: AnyWindowHandle, entity: Entity<Atlas>, dims: Size<Pixels>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("ATLAS_PREVIEW").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    handle
        .update(cx, |_, w, cx| {
            w.resize(size(dims.width + px(1.), dims.height + px(1.)));
            entity.update(cx, |s, cx| {
                s.dark = false;
                shell::theme(false, cx);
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
                                _ => {}
                            }
                            assert!(!a.timer.enabled());
                        });
                        w.draw(cx).clear(cx);
                    })
                    .unwrap()
            });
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
        cx.update(|cx| {
            cx.quit();
        });
    })
    .detach();
}
