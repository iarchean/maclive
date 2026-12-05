mod backend;
mod icons;
mod main_view;
mod theme;

use anyhow::Result;
use backend::AppBackend;
use gpui::{
    App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem, SystemMenuType,
    TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, point, px,
    size,
};
use main_view::MainAppView;
use tracing::error;

actions!(
    maclive,
    [OpenSettings, OpenLauncher, CloseActiveWindow, QuitApp]
);

/// Opens the fixed-size 760×480 opaque Khua-style Welcome / Launcher window.
pub fn open_launcher_window(backend: AppBackend, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(760.0), px(480.0)), cx);
    if let Err(e) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            is_resizable: false,
            titlebar: Some(TitlebarOptions {
                title: Some("MacLive".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.0), px(16.0))),
            }),
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| MainAppView::new_launcher(backend, window, cx)),
    ) {
        error!(error = %e, "failed to open MacLive launcher window");
    }
    cx.activate(true);
}

/// Opens a pure 1280×720 edge-to-edge Khua-style cinema Player window.
pub fn open_player_window(backend: AppBackend, target: String, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1280.0), px(720.0)), cx);
    if let Err(e) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("MacLive".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(15.0))),
            }),
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| MainAppView::new_player(backend, target, window, cx)),
    ) {
        error!(error = %e, "failed to open MacLive player window");
    }
    cx.activate(true);
    maclive_macos::lock_key_window_aspect_ratio(16.0, 9.0);
}

/// Opens the standalone opaque macOS Preferences / Settings window (from menu bar or ⌘,).
pub fn open_settings_window(backend: AppBackend, cx: &mut App) {
    open_settings_window_for_plugin(backend, None, cx);
}

/// Opens Preferences directly to a specific plugin's detail page (e.g. for login).
pub fn open_settings_window_for_plugin(
    backend: AppBackend,
    plugin_id: Option<String>,
    cx: &mut App,
) {
    let bounds = Bounds::centered(None, size(px(680.0), px(520.0)), cx);
    if let Err(e) = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            is_resizable: false,
            titlebar: Some(TitlebarOptions {
                title: Some("MacLive 偏好设置".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.0), px(16.0))),
            }),
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| MainAppView::new_settings(backend, plugin_id, window, cx)),
    ) {
        error!(error = %e, "failed to open MacLive settings window");
    }
    cx.activate(true);
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("info,maclive_player=info,maclive_plugin=info")
        .init();

    let initial_target = std::env::args().nth(1);
    let backend = AppBackend::init()?;

    let app = Application::new().with_assets(icons::MacLiveAssets);
    let reopen_backend = backend.clone();
    app.on_reopen(move |cx: &mut App| {
        if cx.windows().is_empty() {
            open_launcher_window(reopen_backend.clone(), cx);
        } else {
            cx.activate(true);
        }
    });

    app.run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-n", OpenLauncher, None),
            KeyBinding::new("cmd-w", CloseActiveWindow, None),
            KeyBinding::new("cmd-q", QuitApp, None),
        ]);

        let settings_backend = backend.clone();
        let launcher_backend = backend.clone();
        let quit_backend = backend.clone();
        let quit_hook_backend = backend.clone();
        cx.on_app_quit(move |_| {
            quit_hook_backend.mark_quitting();
            async {}
        })
        .detach();
        cx.on_action(move |_: &QuitApp, cx| {
            quit_backend.mark_quitting();
            cx.quit();
        });
        cx.on_action(move |_: &OpenSettings, cx| {
            open_settings_window(settings_backend.clone(), cx);
        });
        cx.on_action(move |_: &OpenLauncher, cx| {
            open_launcher_window(launcher_backend.clone(), cx);
        });
        cx.on_action(|_: &CloseActiveWindow, cx| {
            if let Some(win) = cx.active_window() {
                let _ = win.update(cx, |_, window, _| window.remove_window());
            }
        });

        cx.set_menus(vec![
            Menu {
                name: "MacLive".into(),
                items: vec![
                    MenuItem::action("偏好设置…", OpenSettings),
                    MenuItem::separator(),
                    MenuItem::os_submenu("服务", SystemMenuType::Services),
                    MenuItem::separator(),
                    MenuItem::action("退出 MacLive", QuitApp),
                ],
            },
            Menu {
                name: "文件".into(),
                items: vec![
                    MenuItem::action("打开引导页", OpenLauncher),
                    MenuItem::separator(),
                    MenuItem::action("关闭窗口", CloseActiveWindow),
                ],
            },
        ]);

        if let Some(target) = initial_target.clone() {
            open_player_window(backend.clone(), target, cx);
        } else {
            open_launcher_window(backend.clone(), cx);
        }
    });

    Ok(())
}
