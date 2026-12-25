pub mod admin;
mod schema;
pub use schema::*;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

pub type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug, Serialize)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    #[serde(rename = "databaseCode", skip_serializing_if = "Option::is_none")]
    pub database_code: Option<String>,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            database_code: None,
        }
    }

    pub fn with_database_code(mut self, code: impl Into<String>) -> Self {
        self.database_code = Some(code.into());
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    Mysql,
    Bigquery,
    Sqlite,
}

impl Engine {
    pub fn uses_password(self) -> bool {
        matches!(self, Self::Postgres | Self::Mysql)
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tls {
    Disabled,
    Preferred,
    Required,
    #[default]
    Verified,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ssh {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity_file: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConnectionHooks {
    pub before_connect: String,
    pub after_disconnect: String,
    pub keep_running: bool,
}

impl ConnectionHooks {
    pub fn is_empty(&self) -> bool {
        self.before_connect.trim().is_empty() && self.after_disconnect.trim().is_empty()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub engine: Engine,
    pub environment: String,
    pub favorite: bool,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub tls: Tls,
    pub ca_file: String,
    pub ssh: Option<Ssh>,
    pub project: String,
    pub billing_project: String,
    pub location: String,
    pub max_bytes_billed: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sqlite_path: String,
    #[serde(default, skip_serializing_if = "ConnectionHooks::is_empty")]
    pub hooks: ConnectionHooks,
}

// Saved IDs are UUIDs. Split only once because database names can contain '/'.
pub fn connection_target(id: &str) -> (&str, Option<&str>) {
    id.split_once('/')
        .map_or((id, None), |(root, db)| (root, Some(db)))
}

impl Profile {
    pub fn postgres_server(&self) -> bool {
        self.engine == Engine::Postgres && self.database.trim().is_empty()
    }

    pub fn database_id(&self, database: &str) -> String {
        format!("{}/{database}", self.id)
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Failure::new("validation", "Enter a connection name."));
        }
        if self.engine == Engine::Sqlite {
            return if std::path::Path::new(&self.sqlite_path).is_absolute() {
                Ok(())
            } else {
                Err(Failure::new("validation", "Choose a SQLite database file."))
            };
        }
        if self.engine == Engine::Bigquery {
            if self.project.trim().is_empty() || self.location.trim().is_empty() {
                return Err(Failure::new(
                    "validation",
                    "Enter the BigQuery project and location.",
                ));
            }
            if !self.max_bytes_billed.is_empty()
                && !self
                    .max_bytes_billed
                    .parse::<u64>()
                    .is_ok_and(|bytes| bytes > 0)
            {
                return Err(Failure::new(
                    "validation",
                    "The maximum billable bytes must be a positive integer.",
                ));
            }
        } else if self.host.trim().is_empty() || self.user.trim().is_empty() || self.port == 0 {
            return Err(Failure::new(
                "validation",
                "Enter the host, port, and user.",
            ));
        }
        if let Some(ssh) = &self.ssh {
            if ssh.host.trim().is_empty() || ssh.user.trim().is_empty() || ssh.port == 0 {
                return Err(Failure::new(
                    "validation",
                    "Enter the SSH host, port, and user.",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Namespace {
    pub name: String,
    pub location: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Object {
    pub namespace: String,
    pub name: String,
    pub kind: String,
    pub location: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub nullable: bool,
    pub primary: bool,
    pub description: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_writes: Option<RowWrites>,
    pub has_more: bool,
    pub total: Option<u64>,
    pub affected: Option<u64>,
    pub elapsed_ms: u64,
    pub bytes_processed: Option<String>,
    pub bytes_billed: Option<String>,
    pub job_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowWrites {
    pub columns: Vec<String>,
    pub keys: Vec<Option<Vec<String>>>,
    pub values: Vec<Vec<Option<String>>>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RowChange {
    Update {
        column: String,
        value: Option<String>,
    },
    Delete,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Browse {
    pub offset: u64,
    pub sort: Option<String>,
    pub descending: bool,
    pub filter_column: Option<String>,
    pub filter_value: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub bytes: Option<String>,
    pub exceeds_limit: bool,
}

#[derive(Default)]
pub struct Operation {
    pub target: Mutex<Option<CancelTarget>>,
}

pub enum CancelTarget {
    Postgres(i32),
    Mysql(u64),
    Bigquery { id: String, location: String },
    Sqlite(std::sync::Arc<std::sync::atomic::AtomicBool>),
}

pub const PAGE_SIZE: usize = 50;
pub const QUERY_LIMIT: usize = 10_000;

#[async_trait]
pub trait Connector: Send + Sync {
    async fn pg_catalog(&self, _editor: &admin::PgEditor) -> Result<admin::PgCatalog> {
        Err(Failure::new(
            "validation",
            "PostgreSQL connection required.",
        ))
    }

    async fn pg_apply(
        &self,
        _editor: &admin::PgEditor,
        _catalog: &admin::PgCatalog,
        _plan: &admin::PgPlan,
        _password: &str,
    ) -> Result<()> {
        Err(Failure::new(
            "validation",
            "PostgreSQL connection required.",
        ))
    }

    async fn close_database(&self) {}

    async fn open_database(&self, _name: &str) -> Result<std::sync::Arc<dyn Connector>> {
        Err(Failure::new("validation", "Select a PostgreSQL server."))
    }

    async fn namespaces(&self) -> Result<Vec<Namespace>>;
    async fn objects(&self, namespace: &Namespace) -> Result<Vec<Object>>;
    async fn design(&self, object: &Object) -> Result<Design>;
    async fn preview_schema(&self, object: &Object, change: &SchemaChange)
        -> Result<SchemaPreview>;
    async fn apply_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
        approved: &SchemaPreview,
    ) -> Result<()>;
    async fn browse(&self, object: &Object, options: Browse) -> Result<Page>;
    async fn mutate_row(
        &self,
        _object: &Object,
        _key: &[String],
        _change: &RowChange,
    ) -> Result<()> {
        Err(Failure::new(
            "unsupported",
            "This table does not support editing rows.",
        ))
    }
    async fn query(&self, sql: &str, location: Option<&str>, operation: &Operation)
        -> Result<Page>;
    async fn cancel(&self, target: &CancelTarget) -> Result<()>;
    async fn estimate(&self, _sql: &str, _location: Option<&str>) -> Result<Estimate> {
        Err(Failure::new(
            "unsupported",
            "Query estimates are available for BigQuery.",
        ))
    }
}
