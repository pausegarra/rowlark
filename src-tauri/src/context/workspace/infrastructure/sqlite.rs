use std::{
    io::ErrorKind,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow},
    Column as _, ConnectOptions, Either, Executor, Row, SqlitePool, Statement, TypeInfo, ValueRef,
};

use super::{
    super::domain::*,
    sql::{browse_statement, column},
};

const MAIN: &str = "main";

pub struct Sqlite {
    pool: SqlitePool,
}

fn sqlite_error(error: sqlx::Error) -> Failure {
    match error
        .as_database_error()
        .and_then(|error| error.code())
        .as_deref()
    {
        Some("9") => Failure::new("cancelled", "Query canceled."),
        Some("26") => Failure::new("validation", "This file is not a SQLite database."),
        _ => Failure::new("sql", error.to_string()),
    }
}

fn file_error(error: std::io::Error) -> Failure {
    if error.kind() == ErrorKind::NotFound {
        Failure::new(
            "notFound",
            "The database file is missing. Edit the connection to choose its new location.",
        )
    } else {
        Failure::new(
            "file",
            format!("Could not access the database file ({error})."),
        )
    }
}

impl Sqlite {
    pub async fn connect(path: &str) -> Result<Self> {
        let path = Path::new(path);
        if !path.is_absolute()
            || !tokio::fs::metadata(path)
                .await
                .map_err(file_error)?
                .is_file()
        {
            return Err(Failure::new("validation", "Choose a SQLite database file."));
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(false)
            .disable_statement_logging();
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .map_err(sqlite_error)?;
        // Opening a SQLite handle alone does not verify the file format.
        sqlx::query("SELECT 1 FROM main.sqlite_schema LIMIT 1")
            .fetch_optional(&pool)
            .await
            .map_err(sqlite_error)?;
        Ok(Self { pool })
    }
}

fn row_values(row: &SqliteRow) -> Result<Vec<Value>> {
    (0..row.len())
        .map(|index| {
            let raw = row.try_get_raw(index)?;
            if raw.is_null() {
                return Ok(Value::Null);
            }
            // SQLite values can have a different storage type in every row.
            Ok(match raw.type_info().name() {
                "INTEGER" => {
                    let value: i64 = row.try_get_unchecked(index)?;
                    if value.unsigned_abs() > 9_007_199_254_740_991 {
                        json!(value.to_string())
                    } else {
                        json!(value)
                    }
                }
                "REAL" => {
                    let value: f64 = row.try_get_unchecked(index)?;
                    if value.is_finite() {
                        json!(value)
                    } else {
                        json!(value.to_string())
                    }
                }
                "BLOB" => json!(STANDARD.encode(row.try_get_unchecked::<&[u8], _>(index)?)),
                _ => json!(row.try_get_unchecked::<&str, _>(index)?),
            })
        })
        .collect::<std::result::Result<_, sqlx::Error>>()
        .map_err(sqlite_error)
}

fn check_namespace(name: &str) -> Result<()> {
    if name != MAIN {
        return Err(Failure::new(
            "notFound",
            "The SQLite schema does not exist.",
        ));
    }
    Ok(())
}

#[async_trait]
impl Connector for Sqlite {
    async fn namespaces(&self) -> Result<Vec<Namespace>> {
        Ok(vec![Namespace {
            name: MAIN.into(),
            location: None,
        }])
    }

    async fn objects(&self, namespace: &Namespace) -> Result<Vec<Object>> {
        check_namespace(&namespace.name)?;
        let objects: Vec<(String, String)> = sqlx::query_as(
            "SELECT name, type FROM main.sqlite_schema WHERE type IN ('table', 'view')
             AND substr(name, 1, 7) <> 'sqlite_' ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(sqlite_error)?;
        Ok(objects
            .into_iter()
            .map(|(name, kind)| Object {
                namespace: MAIN.into(),
                name,
                kind,
                location: None,
            })
            .collect())
    }

    async fn structure(&self, object: &Object) -> Result<Structure> {
        check_namespace(&object.namespace)?;
        let metadata: Vec<(String, String, bool, bool)> = sqlx::query_as(
            r#"SELECT name, type,
               "notnull" = 0 AND NOT (pk > 0 AND upper(type) = 'INTEGER' AND NOT EXISTS (
                   SELECT 1 FROM pragma_index_list(?1, 'main') WHERE origin = 'pk'
               )), pk > 0
               FROM pragma_table_xinfo(?1, 'main') WHERE hidden <> 1 ORDER BY cid"#,
        )
        .bind(&object.name)
        .fetch_all(&self.pool)
        .await
        .map_err(sqlite_error)?;
        if metadata.is_empty() {
            return Err(Failure::new(
                "notFound",
                "The table or view no longer exists.",
            ));
        }
        let indexes = sqlx::query_scalar(
            "SELECT coalesce(sql, name) FROM main.sqlite_schema
             WHERE type = 'index' AND tbl_name = ? ORDER BY name",
        )
        .bind(&object.name)
        .fetch_all(&self.pool)
        .await
        .map_err(sqlite_error)?;
        let columns = metadata
            .into_iter()
            .map(|(name, data_type, nullable, primary)| Column {
                name,
                data_type: if data_type.is_empty() {
                    "ANY".into()
                } else {
                    data_type
                },
                nullable,
                primary,
                description: None,
            })
            .collect();
        Ok(Structure {
            columns,
            indexes,
            description: None,
        })
    }

    async fn browse(&self, object: &Object, options: Browse) -> Result<Page> {
        let start = Instant::now();
        let columns = self.structure(object).await?.columns;
        let statement = browse_statement(Engine::Sqlite, object, &options, &columns)?;
        let mut query = sqlx::query(&statement);
        if let Some(value) = options.filter_column.and(options.filter_value) {
            query = query.bind(value);
        }
        let results = query.fetch_all(&self.pool).await.map_err(sqlite_error)?;
        let rows = results
            .iter()
            .take(PAGE_SIZE)
            .map(row_values)
            .collect::<Result<_>>()?;
        Ok(Page {
            columns,
            rows,
            has_more: results.len() > PAGE_SIZE,
            elapsed_ms: start.elapsed().as_millis() as u64,
            ..Page::default()
        })
    }

    async fn query(
        &self,
        sql: &str,
        _location: Option<&str>,
        operation: &Operation,
    ) -> Result<Page> {
        let start = Instant::now();
        let mut conn = self.pool.acquire().await.map_err(sqlite_error)?;
        conn.close_on_drop();
        let cancelled = Arc::new(AtomicBool::new(false));
        let progress = cancelled.clone();
        conn.lock_handle()
            .await
            .map_err(sqlite_error)?
            .set_progress_handler(1_000, move || !progress.load(Ordering::Relaxed));
        *operation.target.lock().await = Some(CancelTarget::Sqlite(cancelled));

        let output = async {
            let mut stream = sqlx::raw_sql(sql).fetch_many(&mut *conn);
            let mut page = Page::default();
            let mut next_set = false;
            while let Some(item) = stream.try_next().await.map_err(sqlite_error)? {
                match item {
                    Either::Left(_) => next_set = true,
                    Either::Right(row) => {
                        if next_set {
                            page = Page::default();
                            next_set = false;
                        }
                        if page.columns.is_empty() {
                            page.columns = row
                                .columns()
                                .iter()
                                .map(|field| column(field.name(), field.type_info().name()))
                                .collect();
                        }
                        if page.rows.len() < QUERY_LIMIT {
                            page.rows.push(row_values(&row)?);
                        } else {
                            page.has_more = true;
                        }
                    }
                }
            }
            Ok::<_, Failure>(page)
        }
        .await;
        *operation.target.lock().await = None;
        let mut page = output?;
        conn.lock_handle()
            .await
            .map_err(sqlite_error)?
            .remove_progress_handler();
        if page.columns.is_empty()
            && sql.split_whitespace().next().is_some_and(|word| {
                matches!(
                    word.to_ascii_uppercase().as_str(),
                    "SELECT" | "WITH" | "VALUES"
                )
            })
        {
            if let Ok(statement) = conn.prepare(sql).await {
                page.columns = statement
                    .columns()
                    .iter()
                    .map(|field| column(field.name(), field.type_info().name()))
                    .collect();
            }
        }
        // The acquired connection is closed after every editor run, so changes are local to this run.
        let changes: u64 = sqlx::query_scalar::<_, i64>("SELECT total_changes()")
            .fetch_one(&mut *conn)
            .await
            .map_err(sqlite_error)? as u64;
        page.affected = (changes > 0 || page.columns.is_empty()).then_some(changes);
        page.elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(page)
    }

    async fn cancel(&self, target: &CancelTarget) -> Result<()> {
        if let CancelTarget::Sqlite(cancelled) = target {
            cancelled.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}
