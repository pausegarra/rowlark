use std::{path::Path, sync::Arc};

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use super::{super::application::Workspace, approval::DesktopApproval, mcp, tauri::copy_text};

const OPEN: &str = "rowlark-tray-open";
const MCP_CONFIG: &str = "rowlark-tray-mcp";
const QUIT: &str = "rowlark-tray-quit";

pub(super) fn show_workspace(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub(super) fn install(
    app: &AppHandle,
    folder: &Path,
    workspace: Arc<Workspace>,
) -> tauri::Result<()> {
    let approval = Arc::new(DesktopApproval::new(app.clone()));
    let config = mcp::start(folder, workspace, approval);
    let config_label = if config.is_ok() {
        "Copy MCP configuration"
    } else {
        "MCP unavailable…"
    };
    let open = MenuItem::with_id(app, OPEN, "Open Rowlark", true, None::<&str>)?;
    let copy = MenuItem::with_id(app, MCP_CONFIG, config_label, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "Quit Rowlark", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &copy, &separator, &quit])?;
    let mut tray = TrayIconBuilder::with_id("rowlark")
        .tooltip("Rowlark")
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            OPEN => show_workspace(app),
            MCP_CONFIG => match &config {
                Ok(config) => {
                    let app = app.clone();
                    let config = config.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = copy_text(config).await {
                            app.dialog()
                                .message(error.message)
                                .title("Rowlark MCP")
                                .show(|_| {});
                        }
                    });
                }
                Err(error) => {
                    app.dialog()
                        .message(format!("Could not start the local MCP server. {error}"))
                        .title("Rowlark MCP")
                        .kind(MessageDialogKind::Error)
                        .show(|_| {});
                }
            },
            QUIT => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}
