use std::{
    hash::{DefaultHasher, Hash, Hasher},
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
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{
    query::Query,
    sqlite::{SqliteArguments, SqliteConnectOptions, SqlitePoolOptions, SqliteRow},
    Column as _, ConnectOptions, Either, Executor, Row, Sqlite as SqliteDb, SqlitePool, Statement,
    TypeInfo, ValueRef,
};

use super::{
    super::domain::*,
    row_write::{check_affected, row_changed},
    sql::{browse_statement, column, quote, table_name},
};

const MAIN: &str = "main";

pub struct Sqlite {
    pool: SqlitePool,
}

struct SqliteWriteTarget {
    columns: Vec<String>,
    editable: Vec<usize>,
    primary: Vec<usize>,
    rowid: Option<&'static str>,
}

pub(super) fn sqlite_error(error: sqlx::Error) -> Failure {
    let Some(db) = error.as_database_error() else {
        return Failure::new("sql", error.to_string());
    };
    let code = db.code().unwrap_or_default();
    let failure = match code.parse::<u32>().ok().map(|code| code & 0xff) {
        Some(9) => Failure::new("cancelled", "Query canceled."),
        Some(26) => Failure::new("validation", "This file is not a SQLite database."),
        // SQLITE_PERM, SQLITE_READONLY (including extended codes), SQLITE_AUTH.
        Some(3 | 8 | 23) => Failure::new("permission", db.message()),
        _ => Failure::new("sql", db.message()),
    };
    failure.with_database_code(code.into_owned())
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
    async fn browse_columns(&self, object: &Object) -> Result<Vec<Column>> {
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
        Ok(columns)
    }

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

    async fn write_target<'a>(
        &self,
        object: &Object,
        executor: impl Executor<'a, Database = SqliteDb>,
    ) -> Result<Option<SqliteWriteTarget>> {
        check_namespace(&object.namespace)?;
        if object.kind != "table" {
            return Ok(None);
        }
        let metadata: Vec<(String, String, bool, bool)> = sqlx::query_as(
            "SELECT name, type, hidden = 0 AND upper(type) NOT IN ('', 'BLOB', 'ANY'), pk > 0
             FROM pragma_table_xinfo(?1, 'main')
             WHERE EXISTS (
               SELECT 1 FROM pragma_table_list(?1) WHERE schema = 'main' AND type = 'table'
             ) ORDER BY cid",
        )
        .bind(&object.name)
        .fetch_all(executor)
        .await
        .map_err(sqlite_error)?;
        let primary: Vec<_> = metadata
            .iter()
            .enumerate()
            .filter_map(|(index, (_, _, _, primary))| primary.then_some(index))
            .collect();
        let rowid = if primary.is_empty() && metadata.len() < 2000 {
            ["rowid", "_rowid_", "oid"].into_iter().find(|alias| {
                !metadata
                    .iter()
                    .any(|(name, _, _, _)| name.eq_ignore_ascii_case(alias))
            })
        } else {
            None
        };
        let editable = metadata
            .iter()
            .enumerate()
            .filter_map(|(index, (_, _, editable, _))| editable.then_some(index))
            .collect();
        Ok(
            (!metadata.is_empty() && (rowid.is_some() || !primary.is_empty())).then(|| {
                SqliteWriteTarget {
                    columns: metadata.into_iter().map(|(name, _, _, _)| name).collect(),
                    editable,
                    primary,
                    rowid,
                }
            }),
        )
    }
}

#[derive(Deserialize, Serialize, Hash)]
enum Cell {
    Null,
    Integer(i64),
    Real(u64),
    Blob(Vec<u8>),
    Text(String),
}

impl Cell {
    fn display(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Integer(value) if value.unsigned_abs() > 9_007_199_254_740_991 => {
                json!(value.to_string())
            }
            Self::Integer(value) => json!(value),
            Self::Real(bits) => {
                let value = f64::from_bits(bits);
                if value.is_finite() {
                    json!(value)
                } else {
                    json!(value.to_string())
                }
            }
            Self::Blob(value) => json!(STANDARD.encode(value)),
            Self::Text(value) => json!(value),
        }
    }

    fn edit_text(&self) -> Option<String> {
        match self {
            Self::Integer(value) => Some(value.to_string()),
            Self::Real(bits) => Some(f64::from_bits(*bits).to_string()),
            Self::Text(value) => Some(value.clone()),
            Self::Null | Self::Blob(_) => None,
        }
    }
}

fn bind_key<'a>(
    mut query: Query<'a, SqliteDb, SqliteArguments<'a>>,
    key: &'a [Cell],
) -> Query<'a, SqliteDb, SqliteArguments<'a>> {
    for cell in key {
        query = match cell {
            Cell::Integer(value) => query.bind(*value),
            Cell::Real(bits) => query.bind(f64::from_bits(*bits)),
            Cell::Text(value) => query.bind(value.as_str()),
            Cell::Blob(value) => query.bind(value.as_slice()),
            Cell::Null => query.bind(None::<String>),
        };
    }
    query
}

fn row_cells(row: &SqliteRow, count: usize) -> Result<Vec<Cell>> {
    (0..count)
        .map(|index| {
            let raw = row.try_get_raw(index)?;
            if raw.is_null() {
                return Ok(Cell::Null);
            }
            // SQLite values can have a different storage type in every row.
            Ok(match raw.type_info().name() {
                "INTEGER" => Cell::Integer(row.try_get_unchecked(index)?),
                "REAL" => Cell::Real(row.try_get_unchecked::<f64, _>(index)?.to_bits()),
                "BLOB" => Cell::Blob(row.try_get_unchecked(index)?),
                _ => Cell::Text(row.try_get_unchecked(index)?),
            })
        })
        .collect::<std::result::Result<_, sqlx::Error>>()
        .map_err(sqlite_error)
}

impl SqliteWriteTarget {
    fn snapshot(&self, cells: &[Cell]) -> String {
        let mut hash = DefaultHasher::new();
        self.columns.hash(&mut hash);
        self.primary.hash(&mut hash);
        self.rowid.hash(&mut hash);
        cells.hash(&mut hash);
        hash.finish().to_string()
    }

    fn row_key(&self, row: &SqliteRow, cells: &[Cell]) -> Result<Option<Vec<String>>> {
        let rowid;
        let keys: Vec<_> = if self.rowid.is_some() {
            rowid = Cell::Integer(row.try_get(cells.len()).map_err(sqlite_error)?);
            vec![&rowid]
        } else {
            self.primary.iter().map(|&index| &cells[index]).collect()
        };
        if keys.iter().any(|cell| matches!(cell, Cell::Null)) {
            return Ok(None);
        }
        let mut key = Vec::with_capacity(keys.len() + 1);
        for cell in keys {
            key.push(
                serde_json::to_string(cell)
                    .map_err(|error| Failure::new("validation", error.to_string()))?,
            );
        }
        key.push(self.snapshot(cells));
        Ok(Some(key))
    }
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

    async fn design(&self, object: &Object) -> Result<Design> {
        super::sqlite_design::design(&self.pool, object).await
    }

    async fn preview_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
    ) -> Result<SchemaPreview> {
        super::sqlite_design::preview(&self.pool, object, change).await
    }

    async fn apply_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
        approved: &SchemaPreview,
    ) -> Result<()> {
        super::sqlite_design::apply(&self.pool, object, change, approved).await
    }

    async fn browse(&self, object: &Object, options: Browse) -> Result<Page> {
        let start = Instant::now();
        let columns = self.browse_columns(object).await?;
        let target = self.write_target(object, &self.pool).await?;
        let projection = target
            .as_ref()
            .and_then(|target| target.rowid)
            .map(|rowid| vec![format!("source.{rowid}")])
            .unwrap_or_default();
        let statement = browse_statement(Engine::Sqlite, object, &options, &columns, projection)?;
        let mut query = sqlx::query(&statement);
        if let Some(value) = options.filter_column.and(options.filter_value) {
            query = query.bind(value);
        }
        let mut results = query.fetch_all(&self.pool).await.map_err(sqlite_error)?;
        let has_more = results.len() > PAGE_SIZE;
        results.truncate(PAGE_SIZE);
        let mut row_writes = target.as_ref().map(|target| RowWrites {
            columns: target
                .editable
                .iter()
                .map(|&index| target.columns[index].clone())
                .collect(),
            keys: Vec::with_capacity(results.len()),
            values: Vec::with_capacity(results.len()),
        });
        let mut rows = Vec::with_capacity(results.len());
        for result in &results {
            let cells = row_cells(result, columns.len())?;
            if let Some((target, writes)) = target.as_ref().zip(row_writes.as_mut()) {
                writes.keys.push(target.row_key(result, &cells)?);
                writes.values.push(
                    target
                        .editable
                        .iter()
                        .map(|&index| cells[index].edit_text())
                        .collect(),
                );
            }
            rows.push(cells.into_iter().map(Cell::display).collect());
        }
        Ok(Page {
            columns,
            rows,
            row_writes,
            has_more,
            elapsed_ms: start.elapsed().as_millis() as u64,
            ..Page::default()
        })
    }

    async fn mutate_row(&self, object: &Object, key: &[String], change: &RowChange) -> Result<()> {
        // Hold the write reservation across the snapshot check and the write.
        let mut transaction = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(sqlite_error)?;
        let target = self
            .write_target(object, &mut *transaction)
            .await?
            .ok_or_else(|| {
                Failure::new("unsupported", "This table does not support editing rows.")
            })?;
        let fields = if let Some(field) = target.rowid {
            vec![field]
        } else {
            target
                .primary
                .iter()
                .map(|&index| target.columns[index].as_str())
                .collect()
        };
        let (snapshot, parts) = key
            .split_last()
            .filter(|(_, parts)| parts.len() == fields.len())
            .ok_or_else(row_changed)?;
        let key = parts
            .iter()
            .map(|part| serde_json::from_str(part))
            .collect::<serde_json::Result<Vec<Cell>>>()
            .map_err(|_| row_changed())?;
        let table = table_name(Engine::Sqlite, object);
        let predicate = fields
            .iter()
            .map(|field| format!("source.{} = ?", quote(Engine::Sqlite, field)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let read = format!("SELECT source.* FROM {table} AS source WHERE {predicate} LIMIT 2");
        let rows = bind_key(sqlx::query(&read), &key)
            .fetch_all(&mut *transaction)
            .await
            .map_err(sqlite_error)?;
        check_affected(rows.len() as u64)?;
        let cells = row_cells(&rows[0], target.columns.len())?;
        if target.snapshot(&cells) != *snapshot {
            return Err(row_changed());
        }
        let (statement, value) = match change {
            RowChange::Delete => (format!("DELETE FROM {table} AS source"), None),
            RowChange::Update { column, value } => {
                let editable = target.editable.iter().any(|&index| {
                    target.columns[index] == *column && !matches!(cells[index], Cell::Blob(_))
                });
                if !editable {
                    return Err(Failure::new("validation", "This column cannot be edited."));
                }
                let column = quote(Engine::Sqlite, column);
                (
                    format!("UPDATE {table} AS source SET {column} = ?"),
                    Some(value),
                )
            }
        };
        let sql = format!("{statement} WHERE {predicate}");
        let mut query = sqlx::query(&sql);
        if let Some(value) = value {
            query = query.bind(value.as_deref());
        }
        let result = bind_key(query, &key)
            .execute(&mut *transaction)
            .await
            .map_err(sqlite_error)?;
        check_affected(result.rows_affected())?;
        transaction.commit().await.map_err(sqlite_error)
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
                            page.rows.push(
                                row_cells(&row, row.len())?
                                    .into_iter()
                                    .map(Cell::display)
                                    .collect(),
                            );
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
