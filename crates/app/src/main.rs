//! Lotype native desktop notes application (`lotype` single binary).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod ai;
mod icons;
mod platform;
mod prefs;
mod shell;
mod updater;

use std::path::PathBuf;

use gpui::{
    App, AppContext, BorrowAppContext, Bounds, Global, KeyBinding, Menu, MenuItem, WeakEntity,
    WindowBounds, px, size,
};
use gpui_component::{Root, Theme};

use shell::{AppWindow, CloseWindow, MinimizeWindow, Quit};

#[derive(Default)]
struct OpenWindows(Vec<WeakEntity<AppWindow>>);

impl Global for OpenWindows {}

fn open_main_window(
    cx: &mut App,
    runtime: tokio::runtime::Handle,
    initial_workspace: Option<PathBuf>,
) {
    let bounds = Bounds::centered(None, size(px(1240.), px(820.)), cx);
    let mut options = platform::window_options("Lotype");
    options.window_bounds = Some(WindowBounds::Windowed(bounds));
    let open = cx.open_window(options, move |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        let app = cx.new(|cx| AppWindow::new(runtime, initial_workspace, window, cx));
        let weak = app.downgrade();
        cx.update_default_global::<OpenWindows, _>(|list, _| {
            list.0.retain(|w| w.upgrade().is_some());
            list.0.push(weak);
        });
        cx.new(|cx| Root::new(app, window, cx))
    });
    cx.spawn(async move |cx| {
        open.await.expect("failed to open Lotype window");
        cx.update(|cx| cx.activate(true));
    })
    .detach();
}

fn main() {
    let initial_workspace = std::env::args_os().nth(1).map(PathBuf::from);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to initialize Tokio runtime");
    let handle = runtime.handle().clone();

    let reopen_handle = handle.clone();
    let app = gpui_platform::application();
    app.on_reopen(move |cx: &mut App| {
        if cx.windows().is_empty() {
            open_main_window(cx, reopen_handle.clone(), None);
        } else {
            cx.activate(true);
        }
    });
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        Theme::sync_system_appearance(None, cx);

        #[cfg(target_os = "macos")]
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-m", MinimizeWindow, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
        ]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([
            KeyBinding::new("ctrl-q", Quit, None),
            KeyBinding::new("ctrl-w", CloseWindow, None),
        ]);

        cx.on_action(|_: &Quit, cx| {
            let windows = cx
                .try_global::<OpenWindows>()
                .map(|g| g.0.clone())
                .unwrap_or_default();
            let mut waiters = Vec::new();
            for weak in windows {
                if let Ok(w) = weak.update(cx, |view, cx| view.flush_dirty_and_waiters(cx)) {
                    waiters.extend(w);
                }
            }
            if waiters.is_empty() {
                cx.quit();
            } else {
                cx.spawn(async move |cx| {
                    for rx in waiters {
                        let _ = rx.recv().await;
                    }
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
        cx.on_action(|_: &MinimizeWindow, cx| {
            // Defer so the action's own `active_window.update(...)` lease has
            // been returned before we borrow the window again to minimize it.
            cx.defer(|cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, _| window.minimize_window());
                }
            });
        });

        cx.set_menus([
            Menu::new("Lotype").items([MenuItem::action("Quit Lotype", Quit)]),
            Menu::new("File").items([MenuItem::action("Close", CloseWindow)]),
            Menu::new("Window").items([MenuItem::action("Minimize", MinimizeWindow)]),
        ]);

        open_main_window(cx, handle, initial_workspace);
    });
}
