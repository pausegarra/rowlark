use std::{io::Write, sync::Arc};

use async_trait::async_trait;
use serde_json::{json, Value};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem, Submenu, WINDOW_SUBMENU_ID},
    AppHandle, Emitter, Manager, State, Wry,
};
use tauri_plugin_dialog::DialogExt;

use super::{
    super::{
        application::{OpenConnection, Workspace},
        domain::*,
    },
    bigquery::{Adc, BigQuery},
    sql::Sql,
    storage::FileProfiles,
};

#[derive(Default)]
struct Connectors {
    adc: Arc<Adc>,
}

#[async_trait]
impl OpenConnection for Connectors {
    async fn open(&self, profile: &Profile, password: &str) -> Result<Arc<dyn Connector>> {
        if profile.engine == Engine::Bigquery {
            Ok(Arc::new(BigQuery::new(profile, self.adc.clone())?))
        } else {
            Ok(Arc::new(Sql::connect(profile, password).await?))
        }
    }
}

#[tauri::command]
async fn profiles(state: State<'_, Workspace>) -> Result<Vec<Profile>> {
    state.list().await
}

#[tauri::command]
async fn login_adc(adc: State<'_, Arc<Adc>>) -> Result<()> {
    adc.login().await
}

#[tauri::command]
async fn save_profile(
    state: State<'_, Workspace>,
    profile: Profile,
    password: Option<String>,
) -> Result<()> {
    state.save(profile, password).await
}

#[tauri::command]
async fn delete_profile(state: State<'_, Workspace>, id: String) -> Result<()> {
    state.remove(&id).await
}

#[tauri::command]
async fn test_profile(
    state: State<'_, Workspace>,
    profile: Profile,
    password: Option<String>,
) -> Result<()> {
    state.test(profile, password).await
}

#[tauri::command]
async fn connect(state: State<'_, Workspace>, id: String) -> Result<Vec<Namespace>> {
    state.connect(&id).await
}

#[tauri::command]
async fn disconnect(state: State<'_, Workspace>, id: String) -> Result<()> {
    state.disconnect(&id).await;
    Ok(())
}

#[tauri::command]
async fn objects(
    state: State<'_, Workspace>,
    id: String,
    namespace: Namespace,
) -> Result<Vec<Object>> {
    state.session(&id).await?.objects(&namespace).await
}

#[tauri::command]
async fn structure(state: State<'_, Workspace>, id: String, object: Object) -> Result<Structure> {
    state.session(&id).await?.structure(&object).await
}

#[tauri::command]
async fn browse(
    state: State<'_, Workspace>,
    id: String,
    object: Object,
    options: Browse,
) -> Result<Page> {
    state.session(&id).await?.browse(&object, options).await
}

#[tauri::command]
async fn run(
    state: State<'_, Workspace>,
    id: String,
    operation_id: String,
    sql: String,
    location: Option<String>,
    confirmed: bool,
) -> Result<Page> {
    state
        .run(&id, operation_id, &sql, location.as_deref(), confirmed)
        .await
}

#[tauri::command]
async fn cancel(state: State<'_, Workspace>, operation_id: String) -> Result<()> {
    state.cancel(&operation_id).await
}

#[tauri::command]
async fn estimate(
    state: State<'_, Workspace>,
    id: String,
    sql: String,
    location: Option<String>,
) -> Result<Estimate> {
    state
        .session(&id)
        .await?
        .estimate(&sql, location.as_deref())
        .await
}

fn write_error(error: impl std::fmt::Display) -> Failure {
    Failure::new("export", format!("Export failed ({error})."))
}

#[tauri::command]
async fn copy_text(content: String) -> Result<()> {
    use std::process::Stdio;
    use tokio::{io::AsyncWriteExt, process::Command};

    let mut child = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(write_error)?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| write_error("Clipboard unavailable."))?;
    input
        .write_all(content.as_bytes())
        .await
        .map_err(write_error)?;
    drop(input);
    let status = child.wait().await.map_err(write_error)?;
    if !status.success() {
        return Err(Failure::new(
            "clipboard",
            "Could not copy to the clipboard.",
        ));
    }
    Ok(())
}

#[tauri::command]
async fn export_data(
    app: AppHandle,
    format: String,
    name: String,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
) -> Result<bool> {
    let (label, extension) = match format.as_str() {
        "csv" => ("CSV", "csv"),
        "json" => ("JSON", "json"),
        _ => return Err(Failure::new("validation", "Unsupported export format.")),
    };
    let safe_name = name.replace(['/', '\\', ':', '\n', '\r'], "_");
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .set_file_name(format!("{safe_name}.{extension}"))
            .add_filter(label, &[extension])
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file.into_path().map_err(write_error)?;
        let folder = path
            .parent()
            .ok_or_else(|| write_error("Invalid file path."))?;
        let mut temporary = tempfile::NamedTempFile::new_in(folder).map_err(write_error)?;
        if extension == "csv" {
            let mut csv = csv::Writer::from_writer(&mut temporary);
            csv.write_record(&columns).map_err(write_error)?;
            for row in &rows {
                csv.write_record(row.iter().map(|value| match value {
                    Value::Null => String::new(),
                    Value::String(value) => value.clone(),
                    _ => value.to_string(),
                }))
                .map_err(write_error)?;
            }
            csv.flush().map_err(write_error)?;
        } else {
            serde_json::to_writer_pretty(
                &mut temporary,
                &json!({ "columns": columns, "rows": rows }),
            )
            .map_err(write_error)?;
        }
        temporary.flush().map_err(write_error)?;
        temporary.persist(path).map_err(write_error)?;
        Ok(true)
    })
    .await
    .map_err(write_error)?
}

const CLOSE: &str = "rowlark-close";
const CLOSE_WINDOW: &str = "rowlark-close-window";

fn workspace_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let close = MenuItem::with_id(app, CLOSE, "Close", true, Some("CmdOrCtrl+W"))?;
    let close_window = MenuItem::with_id(app, CLOSE_WINDOW, "Close Window", true, None::<&str>)?;

    // macOS adds its own window actions to the predefined Close items.
    // Replace both submenus so only the workspace action owns Cmd+W.
    for (index, item) in menu.items()?.into_iter().enumerate() {
        let Some(submenu) = item.as_submenu() else {
            continue;
        };
        let replacement = if submenu.id().as_ref() == WINDOW_SUBMENU_ID {
            Submenu::with_id_and_items(
                app,
                WINDOW_SUBMENU_ID,
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(app, None)?,
                    &PredefinedMenuItem::maximize(app, None)?,
                    &PredefinedMenuItem::separator(app)?,
                    &close_window,
                ],
            )?
        } else if submenu.text()? == "File" {
            Submenu::with_items(app, "File", true, &[&close])?
        } else {
            continue;
        };
        menu.remove_at(index)?;
        menu.insert(&replacement, index)?;
    }
    Ok(menu)
}

pub fn start() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .menu(workspace_menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            CLOSE => {
                let _ = app.emit_to("main", CLOSE, ());
            }
            CLOSE_WINDOW => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.close();
                }
            }
            _ => {}
        })
        .setup(|app| {
            let folder = app.path().app_data_dir()?;
            let connectors = Connectors::default();
            app.manage(connectors.adc.clone());
            app.manage(Workspace::new(
                Box::new(FileProfiles::new(&folder)),
                Box::new(connectors),
            ));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            profiles,
            login_adc,
            save_profile,
            delete_profile,
            test_profile,
            connect,
            disconnect,
            objects,
            structure,
            browse,
            run,
            cancel,
            estimate,
            export_data,
            copy_text,
        ])
        .run(tauri::generate_context!())
        .expect("error starting Rowlark");
}
