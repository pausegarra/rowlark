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
    sqlite::Sqlite,
    storage::FileProfiles,
};

#[derive(Default)]
struct Connectors {
    adc: Arc<Adc>,
}

#[async_trait]
impl OpenConnection for Connectors {
    async fn open(&self, profile: &Profile, password: &str) -> Result<Arc<dyn Connector>> {
        match profile.engine {
            Engine::Bigquery => Ok(Arc::new(BigQuery::new(profile, self.adc.clone())?)),
            Engine::Sqlite => Ok(Arc::new(Sqlite::connect(&profile.sqlite_path).await?)),
            Engine::Postgres | Engine::Mysql => Ok(Arc::new(Sql::connect(profile, password).await?)),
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
async fn pick_sqlite_file(app: AppHandle) -> Result<Option<String>> {
    let file = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Choose SQLite database")
            .blocking_pick_file()
    })
    .await
    .map_err(|error| Failure::new("file", error.to_string()))?;
    file.map(|file| {
        let path = file
            .into_path()
            .map_err(|error| Failure::new("file", error.to_string()))?;
        path.into_os_string().into_string().map_err(|_| {
            Failure::new(
                "file",
                "The database path contains characters Rowlark cannot read.",
            )
        })
    })
    .transpose()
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
async fn design(state: State<'_, Workspace>, id: String, object: Object) -> Result<Design> {
    let mut design = state.session(&id).await?.design(&object).await?;
    design.revision = design.revision();
    Ok(design)
}

#[tauri::command]
async fn preview_schema(
    state: State<'_, Workspace>,
    id: String,
    object: Object,
    change: SchemaChange,
) -> Result<SchemaPreview> {
    state
        .session(&id)
        .await?
        .preview_schema(&object, &change)
        .await
}

#[tauri::command]
async fn apply_schema(
    state: State<'_, Workspace>,
    id: String,
    object: Object,
    change: SchemaChange,
    preview: SchemaPreview,
    confirmed: bool,
) -> Result<()> {
    state
        .apply_schema(&id, &object, &change, &preview, confirmed)
        .await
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
async fn mutate_row(
    state: State<'_, Workspace>,
    id: String,
    object: Object,
    key: Vec<String>,
    change: RowChange,
    confirmed: bool,
) -> Result<()> {
    state
        .mutate_row(&id, &object, &key, &change, confirmed)
        .await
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
            pick_sqlite_file,
            save_profile,
            delete_profile,
            test_profile,
            connect,
            disconnect,
            objects,
            design,
            preview_schema,
            apply_schema,
            browse,
            mutate_row,
            run,
            cancel,
            estimate,
            export_data,
            copy_text,
        ])
        .run(tauri::generate_context!())
        .expect("error starting Rowlark");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sqlite_profile(path: &std::path::Path) -> Profile {
        serde_json::from_value(json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "name": "Local fixture", "engine": "sqlite", "environment": "local",
            "favorite": false, "host": "", "port": 0, "database": "", "user": "",
            "tls": "disabled", "caFile": "", "ssh": null, "project": "",
            "billingProject": "", "location": "", "maxBytesBilled": "",
            "sqlitePath": path.to_str().unwrap(),
        }))
        .unwrap()
    }

    fn workspace(folder: &std::path::Path) -> Workspace {
        Workspace::new(
            Box::new(FileProfiles::new(folder)),
            Box::new(Connectors::default()),
        )
    }

    #[tokio::test]
    async fn sqlite_changes_only_the_selected_composite_key() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("rows.sqlite");
        std::fs::File::create(&path).unwrap();
        let profile = sqlite_profile(&path);
        let id = profile.id.clone();
        let workspace = workspace(folder.path());
        workspace.save(profile, None).await.unwrap();
        let namespaces = workspace.connect(&id).await.unwrap();
        let session = workspace.session(&id).await.unwrap();
        session
            .query(
                r#"
            CREATE TABLE "odd"" name" (part INTEGER, "other" TEXT, label TEXT,
                derived TEXT GENERATED ALWAYS AS (upper(label)),
                PRIMARY KEY (part, "other")) WITHOUT ROWID;
            INSERT INTO "odd"" name" (part, "other", label) VALUES
                (9223372036854775807, 'a', 'first'), (9223372036854775807, 'b', 'second');
            CREATE VIEW row_view AS SELECT * FROM "odd"" name";
        "#,
                None,
                &Operation::default(),
            )
            .await
            .unwrap();
        let objects = session.objects(&namespaces[0]).await.unwrap();
        let page = session
            .browse(&objects[0], Browse::default())
            .await
            .unwrap();
        let writes = page.row_writes.unwrap();
        assert!(!writes.columns.contains(&"derived".into()));
        let key = writes.keys[1].as_ref().unwrap();
        let change = RowChange::Update {
            column: "label".into(),
            value: None,
        };
        workspace
            .mutate_row(&id, &objects[0], key, &change, false)
            .await
            .unwrap();
        let page = session
            .browse(&objects[0], Browse::default())
            .await
            .unwrap();
        assert_eq!(page.rows[0][2], "first");
        assert_eq!(page.rows[1][2], Value::Null);
        assert_eq!(
            workspace
                .mutate_row(&id, &objects[0], key, &RowChange::Delete, false)
                .await
                .unwrap_err()
                .code,
            "confirmation"
        );
        assert_eq!(
            workspace
                .mutate_row(&id, &objects[0], key, &RowChange::Delete, true)
                .await
                .unwrap_err()
                .code,
            "rowChanged"
        );
        let writes = page.row_writes.unwrap();
        let key = writes.keys[1].as_ref().unwrap();
        workspace
            .mutate_row(&id, &objects[0], key, &RowChange::Delete, true)
            .await
            .unwrap();
        let page = session
            .browse(&objects[0], Browse::default())
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0][2], "first");
        assert!(session
            .browse(&objects[1], Browse::default())
            .await
            .unwrap()
            .row_writes
            .is_none());
    }

    #[tokio::test]
    async fn sqlite_profile_reopens_original_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Local #1? 数据");
        std::fs::File::create(&path).unwrap();
        let profile = sqlite_profile(&path);
        let id = profile.id.clone();
        let first = workspace(folder.path());
        first.test(profile.clone(), None).await.unwrap();
        first.save(profile, None).await.unwrap();
        first.connect(&id).await.unwrap();
        first.run(&id, "write".into(), r#"
            CREATE TABLE "odd"" name" (id INTEGER PRIMARY KEY, label TEXT, payload);
            CREATE VIEW sample AS SELECT id FROM "odd"" name";
            CREATE INDEX sample_label ON "odd"" name" (label);
            INSERT INTO "odd"" name" VALUES (1, 'Hello %_ world', x'00FF'), (2, 'Hello world', NULL);
        "#, None, false).await.unwrap();
        first.disconnect(&id).await;
        drop(first);

        let reopened = workspace(folder.path());
        let saved = reopened.list().await.unwrap();
        assert_eq!(
            serde_json::to_value(&saved[0]).unwrap()["sqlitePath"],
            path.to_str().unwrap()
        );
        let namespaces = reopened.connect(&id).await.unwrap();
        let session = reopened.session(&id).await.unwrap();
        let objects = session.objects(&namespaces[0]).await.unwrap();
        assert!(objects
            .iter()
            .any(|object| object.name == "sample" && object.kind == "view"));
        let table = objects
            .iter()
            .find(|object| object.name == "odd\" name")
            .unwrap();
        let structure = session.design(table).await.unwrap();
        assert!(structure.columns[0].column.primary);
        assert_eq!(structure.indexes.len(), 1);
        let page = session
            .browse(
                table,
                Browse {
                    filter_column: Some("label".into()),
                    filter_value: Some("%_".into()),
                    ..Browse::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            page.rows,
            vec![vec![json!(1), json!("Hello %_ world"), json!("AP8=")]]
        );

        let result = reopened
            .run(
                &id,
                "read".into(),
                "SELECT 9223372036854775807 AS largest, NULL AS missing, 1.5 AS real",
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            result.rows,
            vec![vec![json!("9223372036854775807"), Value::Null, json!(1.5)]]
        );

        reopened.disconnect(&id).await;
        let moved = folder.path().join("moved.db");
        std::fs::rename(&path, &moved).unwrap();
        let error = reopened.connect(&id).await.err().unwrap();
        assert_eq!(error.code, "notFound");
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn sqlite_save_rejects_non_database_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("invalid.sqlite");
        std::fs::write(&path, "this is not a SQLite database").unwrap();
        let workspace = workspace(folder.path());
        let error = workspace
            .save(sqlite_profile(&path), None)
            .await
            .unwrap_err();
        assert_eq!(error.code, "validation");
        assert!(workspace.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn sqlite_query_can_be_cancelled() {
        use std::time::Duration;

        let file = tempfile::NamedTempFile::new().unwrap();
        let connector = Sqlite::connect(file.path().to_str().unwrap())
            .await
            .unwrap();
        let operation = Operation::default();
        let query = connector.query(
            "WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n + 1 FROM seq) SELECT sum(n) FROM seq",
            None,
            &operation,
        );
        let cancel = async {
            loop {
                if let Some(target) = operation.target.lock().await.as_ref() {
                    return connector.cancel(target).await;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let (output, cancelled) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(query, cancel)
        })
        .await
        .expect("SQLite query should stop when canceled");
        cancelled.unwrap();
        assert_eq!(output.err().unwrap().code, "cancelled");
        assert!(connector.query("SELECT 1", None, &operation).await.is_ok());
    }
}
