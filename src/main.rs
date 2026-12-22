mod context;
mod preferences;
mod ui;

use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    AppContext, Bounds, ClipboardItem, Menu, MenuItem, Size, SystemMenuType, TitlebarOptions,
    WindowBounds, WindowOptions, point, px,
};
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu as TrayMenu, MenuEvent, MenuItem as TrayItem, PredefinedMenuItem},
};

use crate::{
    context::workspace::infrastructure::desktop::{Desktop, DesktopApproval},
    preferences::Preferences,
    ui::{CloseTab, CloseWindow, NewConnection, NewQuery, Quit, Rowlark, Search},
};

const IDENTIFIER: &str = "dev.rowlark.desktop";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home =
        PathBuf::from(std::env::var_os("HOME").ok_or("Could not locate the user home folder.")?);
    let custom_folder = std::env::var_os("ROWLARK_DATA_DIR").map(PathBuf::from);
    let folder = custom_folder
        .clone()
        .unwrap_or_else(|| home.join("Library/Application Support").join(IDENTIFIER));
    let webkit = if custom_folder.is_some() {
        folder.join("WebKit")
    } else {
        home.join("Library/WebKit").join(IDENTIFIER)
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let handle = runtime.handle().clone();
    let prefs = runtime
        .block_on(Preferences::load(&folder, &webkit))
        .map_err(|error| error.to_string());
    let desktop = Arc::new(Desktop::new(&folder));
    let approval = Arc::new(DesktopApproval::new(reveal_app));
    let mcp = desktop
        .start_mcp(&handle, approval)
        .map_err(|error| error.to_string());

    let application =
        gpui::Application::with_platform(Rc::new(gpui_platform_macos::MacPlatform::new(false)))
            .with_assets(ui::icons::Icons);
    application.on_reopen(|cx| {
        cx.activate(true);
        if let Some(window) = cx.windows().first() {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        }
    });
    application.run(move |cx| {
        ui::key_bindings(cx);
        let window_prefs = prefs.as_ref().ok();
        let window_min_size = Size::new(px(760.), px(530.));
        let window_size = window_prefs
            .and_then(|prefs| prefs.window_size)
            .unwrap_or_else(|| Size::new(px(1280.), px(830.)))
            .max(&window_min_size);
        let restored_window = window_prefs
            .and_then(|prefs| prefs.window_position)
            .and_then(|position| {
                let display = cx
                    .displays()
                    .into_iter()
                    .find(|display| display.uuid().ok() == Some(position.display))?;
                let visible = display.visible_bounds();
                let size = window_size.min(&visible.size);
                let last_origin = visible.bottom_right() - point(size.width, size.height);
                let origin = position.origin.clamp(&visible.origin, &last_origin);
                Some((
                    display.id(),
                    WindowBounds::Windowed(Bounds::new(origin, size)),
                ))
            });
        let (display_id, window_bounds) = restored_window.map_or_else(
            || (None, WindowBounds::centered(None, window_size, cx)),
            |(display, bounds)| (Some(display), bounds),
        );
        let options = WindowOptions {
            app_id: Some(IDENTIFIER.to_owned()),
            display_id,
            window_bounds: Some(window_bounds),
            window_min_size: Some(window_min_size),
            titlebar: Some(TitlebarOptions {
                title: Some("Rowlark".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(17.), px(21.))),
            }),
            app_owns_titlebar_drag: true,
            use_display_p3: false,
            ..WindowOptions::default()
        };
        let pending = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Rowlark::new(desktop, handle, folder, prefs, window, cx))
        });
        cx.spawn(async move |cx| match pending.await {
            Ok(window) => cx.update(|cx| configure_window(window, mcp, cx)),
            Err(error) => {
                eprintln!("Could not open Rowlark: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

fn configure_window(
    window: gpui::WindowHandle<Rowlark>,
    mcp: Result<String, String>,
    cx: &mut gpui::App,
) {
    cx.on_action(move |_: &Quit, cx| {
        // GPUI may be dispatching the action while it holds the window.
        cx.defer(move |cx| {
            let _ = window.update(cx, |view, _, cx| view.quit(cx));
        });
    });
    cx.on_action(|_: &CloseWindow, cx| cx.hide());
    cx.set_menus([
        Menu::new("Rowlark").items([
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Quit Rowlark", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Connection…", NewConnection),
            MenuItem::action("New Query", NewQuery),
            MenuItem::separator(),
            MenuItem::action("Close", CloseTab),
        ]),
        ui::query::edit_menu(),
        Menu::new("View").items([MenuItem::action("Search Objects", Search)]),
        Menu::new("Window").items([MenuItem::action("Close Window", CloseWindow)]),
    ]);
    cx.activate(true);
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let tray = install_tray(mcp.is_ok(), sender)
        .map_err(|error| {
            eprintln!("Could not create the Rowlark menu bar item: {error}");
            error
        })
        .ok();
    cx.spawn(async move |cx| {
        let _tray = tray;
        while let Some(event) = events.recv().await {
            let result = cx.update(|cx| {
                window.update(cx, |view, window, cx| match event.as_str() {
                    "rowlark-open" => {
                        cx.activate(true);
                        window.activate_window();
                    }
                    "rowlark-mcp" => match &mcp {
                        Ok(config) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(config.clone()))
                        }
                        Err(error) => {
                            cx.activate(true);
                            window.activate_window();
                            let _ = window.prompt(
                                gpui::PromptLevel::Warning,
                                "Rowlark MCP",
                                Some(&format!("Could not start the local MCP server. {error}")),
                                &["OK"],
                                cx,
                            );
                        }
                    },
                    "rowlark-quit" => view.quit(cx),
                    _ => {}
                })
            });
            if result.is_err() {
                break;
            }
        }
    })
    .detach();
}

fn install_tray(
    mcp_available: bool,
    events: tokio::sync::mpsc::UnboundedSender<String>,
) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let image = image::load_from_memory(ui::BRAND)?
        .resize_exact(36, 36, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let icon = Icon::from_rgba_with_scale(image.into_raw(), 36, 36, 2.)?;
    let open = TrayItem::with_id("rowlark-open", "Open Rowlark", true, None);
    let mcp = TrayItem::with_id(
        "rowlark-mcp",
        if mcp_available {
            "Copy MCP configuration"
        } else {
            "MCP unavailable…"
        },
        true,
        None,
    );
    let quit = TrayItem::with_id("rowlark-quit", "Quit Rowlark", true, None);
    let menu = TrayMenu::with_items(&[&open, &mcp, &PredefinedMenuItem::separator(), &quit])?;
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let _ = events.send(event.id.0);
    })));
    Ok(TrayIconBuilder::new()
        .with_tooltip("Rowlark")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .build()?)
}

fn reveal_app() {
    if let Some(main_thread) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(main_thread);
        app.unhide(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}
