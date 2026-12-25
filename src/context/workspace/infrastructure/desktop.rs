use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::runtime::Handle;

pub use super::approval::DesktopApproval;
use super::{
    super::{
        application::{
            agent_queries::ApproveAgentQuery, OpenConnection, RunningCommand, Workspace,
        },
        domain::{Connector, Engine, Failure, Profile, Result},
    },
    bigquery::{Adc, BigQuery},
    connection_commands, mcp,
    sql::Sql,
    sqlite::Sqlite,
    storage::FileProfiles,
};

pub struct Desktop {
    pub workspace: Arc<Workspace>,
    adc: Arc<Adc>,
    folder: PathBuf,
}

impl Desktop {
    pub fn new(folder: &Path) -> Self {
        let connectors = Connectors::default();
        Self {
            adc: connectors.adc.clone(),
            workspace: Arc::new(Workspace::new(
                Box::new(FileProfiles::new(folder)),
                Box::new(connectors),
            )),
            folder: folder.to_path_buf(),
        }
    }

    pub async fn login_adc(&self) -> Result<()> {
        self.adc.login().await
    }

    pub fn start_mcp(
        &self,
        runtime: &Handle,
        approval: Arc<dyn ApproveAgentQuery>,
    ) -> io::Result<String> {
        mcp::start(&self.folder, self.workspace.clone(), runtime, approval)
    }
}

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
            Engine::Postgres | Engine::Mysql => {
                Ok(Arc::new(Sql::connect(profile, password).await?))
            }
        }
    }

    async fn before_connect(
        &self,
        profile: &Profile,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Option<Box<dyn RunningCommand>>> {
        connection_commands::before_connect(profile, shutdown).await
    }

    async fn after_disconnect(&self, profile: &Profile) -> Result<()> {
        connection_commands::after_disconnect(profile).await
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    pub fn suggested_file_name(self, name: &str) -> String {
        let safe_name = name.replace(['/', '\\', ':', '\n', '\r'], "_");
        let extension = match self {
            Self::Csv => "csv",
            Self::Json => "json",
        };
        format!("{safe_name}.{extension}")
    }
}

pub async fn export_data(
    path: PathBuf,
    format: ExportFormat,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let folder = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(folder).map_err(write_error)?;
        match format {
            ExportFormat::Csv => {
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
            }
            ExportFormat::Json => {
                serde_json::to_writer_pretty(
                    &mut temporary,
                    &json!({ "columns": columns, "rows": rows }),
                )
                .map_err(write_error)?;
            }
        }
        temporary.flush().map_err(write_error)?;
        temporary.persist(path).map_err(write_error)?;
        Ok(())
    })
    .await
    .map_err(write_error)?
}

fn write_error(error: impl std::fmt::Display) -> Failure {
    Failure::new("export", format!("Export failed ({error})."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::workspace::domain::{Browse, Operation, RowChange};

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

    fn workspace(folder: &Path) -> Arc<Workspace> {
        Desktop::new(folder).workspace
    }

    fn profile_with_hooks(path: &std::path::Path, before: String, after: String) -> Profile {
        let mut profile = serde_json::to_value(sqlite_profile(path)).unwrap();
        profile["hooks"] = json!({ "beforeConnect": before, "afterDisconnect": after });
        serde_json::from_value(profile).unwrap()
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL fixture"]
    async fn live_postgres_server() {
        use crate::context::workspace::application::Profiles;

        struct Fixture(Profile);

        #[async_trait]
        impl Profiles for Fixture {
            async fn list(&self) -> Result<Vec<Profile>> {
                Ok(vec![self.0.clone()])
            }
            async fn get(&self, id: &str) -> Result<(Profile, String)> {
                assert_eq!(id, self.0.id);
                Ok((self.0.clone(), "rowlark-test".into()))
            }
            async fn save(&self, _: Profile, _: Option<String>) -> Result<()> {
                unreachable!()
            }
            async fn remove(&self, _: &str) -> Result<()> {
                unreachable!()
            }
        }

        let mut profile = sqlite_profile(Path::new(""));
        profile.engine = Engine::Postgres;
        profile.host = "127.0.0.1".into();
        profile.port = std::env::var("ROWLARK_TEST_POSTGRES_PORT").unwrap().parse().unwrap();
        profile.user = "postgres".into();
        profile.environment = "production".into();
        let workspace = Workspace::new(
            Box::new(Fixture(profile.clone())),
            Box::new(Connectors::default()),
        );
        workspace.test(profile.clone(), None).await.unwrap();
        let databases = workspace.connect(&profile.id).await.unwrap();
        assert!(!databases.iter().any(|db| db.name == "template1"));
        assert!(workspace.session(&profile.id).await.is_err());
        for name in ["postgres", "rowlark"] {
            assert!(databases.iter().any(|db| db.name == name));
            let id = profile.database_id(name);
            assert!(workspace.session(&id).await.is_err());
            let schemas = workspace.connect(&id).await.unwrap();
            let public = schemas.iter().find(|schema| schema.name == "public").unwrap();
            workspace.objects(&id, public).await.unwrap();
        }
        let sql = "SELECT current_database()::text";
        for name in ["rowlark", "postgres", "rowlark"] {
            let id = profile.database_id(name);
            let error = workspace.run(&id, id.clone(), sql, None, false).await.err().unwrap();
            assert_eq!(error.code, "confirmation");
            let page = workspace.run(&id, id.clone(), sql, None, true).await.unwrap();
            assert_eq!(page.rows[0][0], json!(name));
        }
        workspace.disconnect(&profile.id).await.unwrap();
        assert!(workspace.session(&profile.database_id("rowlark")).await.is_err());
        workspace.connect(&profile.id).await.unwrap();
        assert!(workspace.session(&profile.database_id("postgres")).await.is_err());
        workspace.shutdown().await;
    }

    #[tokio::test]
    async fn export_preserves_file_contents_when_a_csv_row_cannot_be_written() {
        let folder = tempfile::tempdir().unwrap();
        let csv = folder
            .path()
            .join(ExportFormat::Csv.suggested_file_name("rows/a"));
        let json = folder
            .path()
            .join(ExportFormat::Json.suggested_file_name("rows/a"));
        let columns = vec!["name".to_owned(), "value".to_owned()];
        let rows = vec![vec![json!("one,two"), Value::Null]];

        export_data(
            csv.clone(),
            ExportFormat::Csv,
            columns.clone(),
            rows.clone(),
        )
        .await
        .unwrap();
        export_data(
            json.clone(),
            ExportFormat::Json,
            columns.clone(),
            rows.clone(),
        )
        .await
        .unwrap();
        let expected = "name,value\n\"one,two\",\n";
        assert_eq!(std::fs::read_to_string(&csv).unwrap(), expected);
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&json).unwrap()).unwrap(),
            json!({ "columns": columns, "rows": rows })
        );

        let error = export_data(
            csv.clone(),
            ExportFormat::Csv,
            columns,
            vec![vec![Value::Null]],
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "export");
        assert_eq!(std::fs::read_to_string(csv).unwrap(), expected);
    }

    #[tokio::test]
    async fn connection_hooks_wrap_tests_and_shared_sessions() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let trace = folder.path().join("trace");
        let profile = profile_with_hooks(
            file.path(),
            format!("printf open >> '{}'", trace.display()),
            format!("printf close >> '{}'", trace.display()),
        );
        let id = profile.id.clone();
        let workspace = workspace(folder.path());
        workspace.save(profile.clone(), None).await.unwrap();
        assert!(!trace.exists());
        assert!(!workspace.test(profile.clone(), None).await.unwrap());
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "openclose");

        let (desktop, lease) =
            tokio::join!(workspace.connect(&id), workspace.open_agent_connection(&id),);
        desktop.unwrap();
        let lease = lease.unwrap();
        assert!(workspace.test(profile, None).await.unwrap());
        workspace.disconnect(&id).await.unwrap();
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "opencloseopen");
        assert!(!workspace.close_agent_connection(&id, &lease).await.unwrap());
        assert_eq!(
            std::fs::read_to_string(&trace).unwrap(),
            "opencloseopenclose"
        );
    }

    #[tokio::test]
    async fn connection_hooks_clean_up_after_failed_database_open() {
        let folder = tempfile::tempdir().unwrap();
        let trace = folder.path().join("trace");
        let profile = profile_with_hooks(
            &folder.path().join("missing.sqlite"),
            format!("printf open > '{}'", trace.display()),
            format!("printf close >> '{}'", trace.display()),
        );
        let workspace = workspace(folder.path());
        assert_eq!(
            workspace.test(profile, None).await.unwrap_err().code,
            "notFound"
        );
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "openclose");
    }

    #[tokio::test]
    async fn connection_hooks_report_failed_commands_and_release_sessions() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let workspace = workspace(folder.path());
        let mut profile = profile_with_hooks(
            file.path(),
            "printf 'login denied' >&2; exit 7".into(),
            "printf 'cleanup failed' >&2; exit 8".into(),
        );
        let error = workspace.test(profile.clone(), None).await.unwrap_err();
        assert_eq!(error.code, "beforeConnect");
        assert!(error.message.contains("login denied"));
        assert!(error.message.contains("cleanup failed"));

        profile.hooks.before_connect.clear();
        let id = profile.id.clone();
        workspace.save(profile, None).await.unwrap();
        workspace.connect(&id).await.unwrap();
        assert_eq!(
            workspace.disconnect(&id).await.unwrap_err().code,
            "afterDisconnect"
        );
        assert!(workspace.session(&id).await.is_err());
        workspace.disconnect(&id).await.unwrap();
    }

    #[tokio::test]
    async fn connection_hooks_use_saved_cleanup_on_edit_and_quit() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let trace = folder.path().join("trace");
        let profile = profile_with_hooks(
            file.path(),
            String::new(),
            format!("printf old >> '{}'", trace.display()),
        );
        let id = profile.id.clone();
        let workspace = workspace(folder.path());
        workspace.save(profile.clone(), None).await.unwrap();
        workspace.connect(&id).await.unwrap();

        let mut updated = profile;
        updated.hooks.after_disconnect = format!("printf new >> '{}'", trace.display());
        workspace.save(updated, None).await.unwrap();
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "old");
        workspace.open_agent_connection(&id).await.unwrap();
        workspace.shutdown().await;
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "oldnew");
        assert_eq!(workspace.connect(&id).await.err().unwrap().code, "shutdown");
    }

    #[tokio::test]
    async fn quitting_cancels_a_pending_before_connect_command() {
        use std::time::Duration;

        let file = tempfile::NamedTempFile::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let trace = folder.path().join("trace");
        let profile = profile_with_hooks(
            file.path(),
            format!("printf started > '{}'; sleep 60", trace.display()),
            format!("printf cleaned >> '{}'", trace.display()),
        );
        let id = profile.id.clone();
        let workspace = workspace(folder.path());
        workspace.save(profile, None).await.unwrap();

        let quit = async {
            while !trace.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            workspace.shutdown().await;
        };
        let (opened, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(workspace.connect(&id), quit)
        })
        .await
        .unwrap();
        assert_eq!(opened.err().unwrap().code, "shutdown");
        assert_eq!(std::fs::read_to_string(&trace).unwrap(), "startedcleaned");
    }

    #[tokio::test]
    async fn mcp_opens_queries_and_releases_saved_connections() {
        use reqwest::StatusCode;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mcp.sqlite");
        std::fs::File::create(&path).unwrap();
        let profile = sqlite_profile(&path);
        let id = profile.id.clone();
        let workspace = workspace(folder.path());
        workspace.save(profile, None).await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let token = "test-token";
        let server_workspace = workspace.clone();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                mcp::router(server_workspace, token, Arc::new(DenyApproval)),
            )
            .await
            .unwrap();
        });
        let client = reqwest::Client::new();
        let send = |body: Value| {
            client
                .post(&url)
                .header("Accept", "application/json, text/event-stream")
                .json(&body)
        };
        let initialize = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "rowlark-test", "version": "1"}
            }
        });
        assert_eq!(
            send(initialize.clone()).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            send(initialize.clone())
                .bearer_auth(token)
                .header("Origin", "https://example.com")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(initialize.clone())
                .bearer_auth(token)
                .header("Host", "example.com")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let initialized: Value = send(initialize)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(initialized["result"]["serverInfo"]["name"], "Rowlark");
        let protocol = initialized["result"]["protocolVersion"].as_str().unwrap();
        let notification = send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .bearer_auth(token)
            .header("MCP-Protocol-Version", protocol)
            .send()
            .await
            .unwrap();
        assert_eq!(notification.status(), StatusCode::ACCEPTED);

        let rpc = async |method: &str, params: Value| -> Value {
            let response: Value = send(json!({
                "jsonrpc": "2.0", "id": 2, "method": method, "params": params
            }))
            .bearer_auth(token)
            .header("MCP-Protocol-Version", protocol)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
            assert!(response["error"].is_null(), "{response}");
            response["result"].clone()
        };
        let call = async |name: &str, arguments: Value| {
            rpc("tools/call", json!({"name": name, "arguments": arguments})).await
        };
        let tools = rpc("tools/list", json!({})).await;
        let names: Vec<_> = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        for name in [
            "list_connections",
            "open_connection",
            "execute_query",
            "close_connection",
        ] {
            assert!(names.contains(&name), "missing tool {name}");
        }
        let list = call("list_connections", json!({})).await;
        assert_eq!(
            list["structuredContent"]["connections"],
            json!([
                {"id": id, "name": "Local fixture", "engine": "sqlite", "environment": "local", "isOpen": false}
            ])
        );
        let before_open = call(
            "execute_query",
            json!({"connectionId": id, "sql": "SELECT 1"}),
        )
        .await;
        assert_eq!(
            before_open["structuredContent"]["error"]["code"],
            "disconnected"
        );
        let unknown = call("open_connection", json!({"connectionId": "missing"})).await;
        assert_eq!(unknown["structuredContent"]["error"]["code"], "notFound");

        let open = async || {
            let opened = call("open_connection", json!({"connectionId": id})).await;
            assert_eq!(opened["structuredContent"]["connectionId"], id);
            opened["structuredContent"]["leaseId"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let close = async |lease: &str| {
            let result = call(
                "close_connection",
                json!({"connectionId": id, "leaseId": lease}),
            )
            .await;
            result["structuredContent"]["isOpen"].as_bool().unwrap()
        };
        let (lease, other_lease) = tokio::join!(open(), open());
        assert_ne!(lease, other_lease);
        let unowned = call(
            "execute_query",
            json!({"connectionId": id, "sql": "SELECT 1"}),
        )
        .await;
        assert_eq!(
            unowned["structuredContent"]["error"]["code"],
            "disconnected"
        );
        assert!(workspace.session(&id).await.is_err());
        let list = call("list_connections", json!({})).await;
        assert_eq!(list["structuredContent"]["connections"][0]["isOpen"], true);

        let query = async |sql: &str| {
            call(
                "execute_query",
                json!({"connectionId": id, "sql": sql, "leaseId": lease}),
            )
            .await
        };
        let page = query(
            "CREATE TABLE sample (n INTEGER); INSERT INTO sample VALUES (42); SELECT n FROM sample",
        )
        .await;
        assert_eq!(page["structuredContent"]["rows"], json!([[42]]));
        assert_eq!(page["structuredContent"]["columns"][0]["name"], "n");

        let bad_sql = query("SELECT * FROM missing_table").await;
        assert_eq!(bad_sql["isError"], true);
        assert_eq!(bad_sql["structuredContent"]["error"]["code"], "sql");
        assert!(bad_sql["structuredContent"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no such table"));

        let denied = query("PRAGMA query_only = ON; INSERT INTO sample VALUES (7)").await;
        assert_eq!(denied["isError"], true);
        assert_eq!(denied["structuredContent"]["error"]["code"], "permission");
        assert_eq!(denied["structuredContent"]["error"]["databaseCode"], "8");

        assert!(close(&other_lease).await);
        assert!(close(&other_lease).await);
        let still_open = query("SELECT n FROM sample").await;
        assert_eq!(still_open["structuredContent"]["rows"], json!([[42]]));
        assert!(!close(&lease).await);
        let disconnected = query("SELECT 1").await;
        assert_eq!(
            disconnected["structuredContent"]["error"]["code"],
            "disconnected"
        );

        workspace.connect(&id).await.unwrap();
        let desktop = call(
            "execute_query",
            json!({"connectionId": id, "sql": "SELECT n FROM sample"}),
        )
        .await;
        assert_eq!(desktop["structuredContent"]["rows"], json!([[42]]));
        let lease = open().await;
        assert!(close(&lease).await, "desktop still owns its open session");
        assert!(workspace.session(&id).await.is_ok());
        let expired = call(
            "execute_query",
            json!({"connectionId": id, "sql": "SELECT 1", "leaseId": lease}),
        )
        .await;
        assert_eq!(
            expired["structuredContent"]["error"]["code"],
            "disconnected"
        );

        let lease = open().await;
        workspace.disconnect(&id).await.unwrap();
        assert!(workspace.session(&id).await.is_err());
        let connected = call(
            "execute_query",
            json!({"connectionId": id, "sql": "SELECT n FROM sample", "leaseId": lease}),
        )
        .await;
        assert_eq!(connected["structuredContent"]["rows"], json!([[42]]));
        assert!(!close(&lease).await);

        let mut production = sqlite_profile(&path);
        production.environment = "production".into();
        let production_id = production.id.clone();
        workspace.save(production, None).await.unwrap();
        let production_open = call("open_connection", json!({"connectionId": production_id})).await;
        let production_lease = production_open["structuredContent"]["leaseId"]
            .as_str()
            .unwrap();
        let declined = call(
            "execute_query",
            json!({
                "connectionId": production_id, "leaseId": production_lease, "sql": "SELECT 1", "confirmed": true
            }),
        )
        .await;
        assert_eq!(declined["isError"], true);
        assert_eq!(
            declined["structuredContent"]["error"]["code"],
            "confirmation"
        );
        server.abort();
    }

    struct DenyApproval;

    #[async_trait]
    impl ApproveAgentQuery for DenyApproval {
        async fn approve(&self, _: &Profile, _: &str, _: Option<&str>) -> bool {
            false
        }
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
        first.disconnect(&id).await.unwrap();
        drop(first);

        let reopened = workspace(folder.path());
        let saved = reopened.list().await.unwrap();
        assert_eq!(
            serde_json::to_value(&saved[0]).unwrap()["sqlitePath"],
            path.to_str().unwrap()
        );
        let namespaces = reopened.connect(&id).await.unwrap();
        let objects = reopened.objects(&id, &namespaces[0]).await.unwrap();
        assert!(objects
            .iter()
            .any(|object| object.name == "sample" && object.kind == "view"));
        let table = objects
            .iter()
            .find(|object| object.name == "odd\" name")
            .unwrap();
        let structure = reopened.design(&id, table).await.unwrap();
        assert_eq!(structure.revision, structure.revision());
        assert!(structure.columns[0].column.primary);
        assert_eq!(structure.indexes.len(), 1);
        let page = reopened
            .browse(
                &id,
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

        reopened.disconnect(&id).await.unwrap();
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
