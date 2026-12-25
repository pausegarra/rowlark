use std::{
    hash::{DefaultHasher, Hash, Hasher},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use sqlx::{
    mysql::{MySqlConnectOptions, MySqlPoolOptions, MySqlRow, MySqlSslMode},
    postgres::{PgConnectOptions, PgPoolOptions, PgRow, PgSslMode},
    Column as _, ConnectOptions, Either, Executor, MySqlPool, PgPool, Row, TypeInfo, ValueRef,
};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
};

use super::super::domain::*;
use super::row_write::{check_affected, WriteTarget};

enum Pool {
    Postgres(PgPool),
    Mysql(MySqlPool),
}

pub struct Sql {
    pool: Pool,
    _tunnel: Option<Arc<Child>>,
    server: bool,
}

pub(super) fn sql_error(error: sqlx::Error) -> Failure {
    if let Some(db) = error.as_database_error() {
        use sqlx::mysql::MySqlDatabaseError;

        if let Some(mysql) = db.try_downcast_ref::<MySqlDatabaseError>() {
            let code = mysql.number();
            let kind = match code {
                1317 => "cancelled",
                1045 | 1698 => "auth",
                1044 | 1142 | 1143 | 1227 | 1370 | 1419 => "permission",
                _ => "sql",
            };
            return Failure::new(kind, db.message()).with_database_code(code.to_string());
        }
        let code = db.code();
        let kind = match code.as_deref() {
            Some("57014") => "cancelled",
            Some("28P01" | "28000") => "auth",
            Some("42501") => "permission",
            _ => "sql",
        };
        let mut failure = Failure::new(kind, db.message());
        failure.database_code = code.map(|code| code.into_owned());
        return failure;
    }
    Failure::new("network", error.to_string())
}

impl Sql {
    async fn browse_columns(&self, object: &Object) -> Result<Vec<Column>> {
        type Metadata = (String, String, bool, bool, Option<String>);
        let metadata: Vec<Metadata> = match &self.pool {
            Pool::Postgres(pool) =>
                sqlx::query_as("SELECT a.attname::text, pg_catalog.format_type(a.atttypid,a.atttypmod), NOT a.attnotnull, EXISTS (SELECT 1 FROM pg_catalog.pg_constraint pk WHERE pk.conrelid=c.oid AND pk.contype='p' AND a.attnum=ANY(pk.conkey)), col_description(c.oid,a.attnum) FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relname=$2 AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum").bind(&object.namespace).bind(&object.name).fetch_all(pool).await.map_err(sql_error)?,
            Pool::Mysql(pool) =>
                sqlx::query("SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE='YES', COLUMN_KEY='PRI', NULLIF(COLUMN_COMMENT,'') FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY ORDINAL_POSITION").bind(&object.namespace).bind(&object.name).try_map(|row: MySqlRow| Ok((row.try_get_unchecked(0)?, row.try_get_unchecked(1)?, row.try_get(2)?, row.try_get(3)?, row.try_get_unchecked(4)?))).fetch_all(pool).await.map_err(sql_error)?,
        };
        if metadata.is_empty() {
            return Err(Failure::new(
                "notFound",
                "The table is missing or your account cannot view its columns.",
            ));
        }
        let columns = metadata
            .into_iter()
            .map(|(name, data_type, nullable, primary, description)| Column {
                name,
                data_type,
                nullable,
                primary,
                description,
            })
            .collect();
        Ok(columns)
    }

    pub async fn connect(profile: &Profile, password: &str) -> Result<Self> {
        let (host, port, tunnel) = match &profile.ssh {
            Some(config) => {
                if profile.tls == Tls::Verified {
                    return Err(Failure::new("validation", "Set TLS to Required for this tunnel, or connect directly to verify the server identity."));
                }
                let (port, child) = tunnel(profile, config).await?;
                ("127.0.0.1", port, Some(child))
            }
            None => (profile.host.as_str(), profile.port, None),
        };
        let timeout = Duration::from_secs(8);
        let pool = match profile.engine {
            Engine::Postgres => {
                let mut options = PgConnectOptions::new()
                    .host(host)
                    .port(port)
                    .database(if profile.postgres_server() {
                        "postgres"
                    } else {
                        &profile.database
                    })
                    .username(&profile.user)
                    .password(password)
                    .application_name("Rowlark")
                    .ssl_mode(match profile.tls {
                        Tls::Disabled => PgSslMode::Disable,
                        Tls::Preferred => PgSslMode::Prefer,
                        Tls::Required => PgSslMode::Require,
                        Tls::Verified => PgSslMode::VerifyFull,
                    })
                    .disable_statement_logging();
                if !profile.ca_file.is_empty() {
                    options = options.ssl_root_cert(&profile.ca_file);
                }
                let pool = match Self::postgres_pool(options.clone()).await {
                    Err(error) if profile.postgres_server() && profile.user != "postgres"
                        && matches!(error.database_code.as_deref(), Some("3D000" | "42501" | "28000")) => {
                        Self::postgres_pool(options.database(&profile.user)).await
                            .map_err(|error| Failure::new(error.code, format!(
                                "Cannot open postgres or the database named after your user. Enter an accessible database. {}", error.message)))?
                    }
                    result => result?,
                };
                Pool::Postgres(pool)
            }
            Engine::Mysql => {
                let mut options = MySqlConnectOptions::new()
                    .host(host)
                    .port(port)
                    .username(&profile.user)
                    .password(password)
                    .ssl_mode(match profile.tls {
                        Tls::Disabled => MySqlSslMode::Disabled,
                        Tls::Preferred => MySqlSslMode::Preferred,
                        Tls::Required => MySqlSslMode::Required,
                        Tls::Verified => MySqlSslMode::VerifyIdentity,
                    })
                    .disable_statement_logging();
                if !profile.database.is_empty() {
                    options = options.database(&profile.database);
                }
                if !profile.ca_file.is_empty() {
                    options = options.ssl_ca(&profile.ca_file);
                }
                Pool::Mysql(
                    MySqlPoolOptions::new()
                        .max_connections(8)
                        .acquire_timeout(timeout)
                        .connect_with(options)
                        .await
                        .map_err(sql_error)?,
                )
            }
            Engine::Bigquery | Engine::Sqlite => unreachable!(),
        };
        Ok(Self {
            pool,
            _tunnel: tunnel.map(Arc::new),
            server: profile.postgres_server(),
        })
    }

    async fn postgres_pool(options: PgConnectOptions) -> Result<PgPool> {
        PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(8))
            .connect_with(options)
            .await
            .map_err(sql_error)
    }

    fn engine(&self) -> Engine {
        match self.pool {
            Pool::Postgres(_) => Engine::Postgres,
            Pool::Mysql(_) => Engine::Mysql,
        }
    }

    async fn write_target(&self, object: &Object) -> Result<Option<(WriteTarget, Vec<String>)>> {
        if object.kind != "table" {
            return Ok(None);
        }
        type WriteColumn = (String, String, bool, bool, Option<String>, Option<String>);
        let metadata: Vec<WriteColumn> = match &self.pool {
            Pool::Postgres(pool) => {
                sqlx::query_as(
                    "SELECT a.attname::text, pg_catalog.format_type(a.atttypid, NULL),
                    coalesce(to_jsonb(a)->>'attgenerated', '') = ''
                    AND coalesce(to_jsonb(a)->>'attidentity', '') <> 'a'
                    AND a.atttypid <> 'bytea'::regtype, false, NULL::text, NULL::text
                 FROM pg_catalog.pg_attribute a
                 JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                 WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p')
                   AND has_table_privilege(c.oid, 'SELECT')
                   AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                )
                .bind(&object.namespace)
                .bind(&object.name)
                .fetch_all(pool)
                .await
            }
            Pool::Mysql(pool) => {
                sqlx::query_as(
                    "SELECT c.COLUMN_NAME, CAST(c.COLUMN_TYPE AS CHAR(256)),
                    c.GENERATION_EXPRESSION = '' AND c.DATA_TYPE NOT IN
                    ('binary', 'varbinary', 'tinyblob', 'blob', 'mediumblob', 'longblob', 'bit',
                     'geometry', 'point', 'linestring', 'polygon', 'multipoint', 'multilinestring',
                     'multipolygon', 'geometrycollection', 'vector'),
                    k.COLUMN_NAME IS NOT NULL, c.CHARACTER_SET_NAME, c.COLLATION_NAME
                 FROM information_schema.COLUMNS c
                 JOIN information_schema.TABLES t USING (TABLE_SCHEMA, TABLE_NAME)
                 LEFT JOIN information_schema.KEY_COLUMN_USAGE k ON k.TABLE_SCHEMA = c.TABLE_SCHEMA
                    AND k.TABLE_NAME = c.TABLE_NAME AND k.COLUMN_NAME = c.COLUMN_NAME
                    AND k.CONSTRAINT_NAME = 'PRIMARY'
                 WHERE c.TABLE_SCHEMA = ? AND c.TABLE_NAME = ? AND t.ENGINE = 'InnoDB'
                 ORDER BY c.ORDINAL_POSITION",
                )
                .bind(&object.namespace)
                .bind(&object.name)
                .fetch_all(pool)
                .await
            }
        }
        .map_err(sql_error)?;
        if metadata.is_empty() {
            return Ok(None);
        }
        let (keys, conditions) = if self.engine() == Engine::Postgres {
            (
                ["tableoid", "ctid", "xmin"]
                    .map(|name| format!("source.{name}::text"))
                    .to_vec(),
                Vec::new(),
            )
        } else {
            let (mut keys, mut conditions): (Vec<_>, Vec<_>) = metadata
                .iter()
                .filter(|(_, _, _, primary, _, _)| *primary)
                .map(|(name, kind, _, _, charset, collation)| {
                    mysql_primary_key(name, kind, charset.as_deref().zip(collation.as_deref()))
                })
                .unzip();
            if keys.is_empty() {
                return Ok(None);
            }
            // Hex encodes binary values and keeps field boundaries distinct from NULL.
            let fields = metadata
                .iter()
                .map(|(name, ..)| {
                    format!(
                        "COALESCE(HEX(CAST({} AS BINARY)), '-')",
                        quote(Engine::Mysql, name)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut schema = DefaultHasher::new();
            metadata.hash(&mut schema);
            let snapshot = format!("SHA2(CONCAT_WS(':', '{}', {fields}), 256)", schema.finish());
            conditions.push(format!("{snapshot} = ?"));
            keys.push(snapshot);
            (keys, conditions)
        };
        let columns = metadata
            .into_iter()
            .filter(|(_, _, editable, ..)| *editable)
            .map(|(name, kind, ..)| (name, kind))
            .collect();
        Ok(Some((WriteTarget { columns, keys }, conditions)))
    }
}

fn mysql_primary_key(name: &str, kind: &str, text: Option<(&str, &str)>) -> (String, String) {
    let field = quote(Engine::Mysql, name);
    let encoded = format!("HEX(CAST({field} AS BINARY))");
    let predicate = match kind.split(['(', ' ']).next().unwrap_or(kind) {
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" => {
            let signedness = if kind.ends_with("unsigned") || kind.ends_with("zerofill") {
                "UNSIGNED"
            } else {
                "SIGNED"
            };
            format!("{field} = CAST(UNHEX(?) AS {signedness})")
        }
        "binary" | "varbinary" => format!("{field} = UNHEX(?)"),
        "char" | "varchar" if text.is_some() => {
            let (charset, collation) = text.unwrap();
            let charset = quote(Engine::Mysql, charset);
            let collation = quote(Engine::Mysql, collation);
            format!("{field} = CONVERT(UNHEX(?) USING {charset}) COLLATE {collation}")
        }
        _ => format!("{encoded} = ?"),
    };
    (encoded, predicate)
}

async fn tunnel(profile: &Profile, config: &Ssh) -> Result<(u16, Child)> {
    if [&profile.host, &config.host]
        .iter()
        .any(|host| host.contains(['\n', '\r', ',', ' ', '[', ']']))
        || config.user.contains(['\n', '\r', '@', ' '])
    {
        return Err(Failure::new(
            "validation",
            "Invalid SSH destination or database host.",
        ));
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|error| Failure::new("ssh", error.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|error| Failure::new("ssh", error.to_string()))?
        .port();
    drop(listener);
    let remote_host = if profile.host.contains(':') {
        format!("[{}]", profile.host)
    } else {
        profile.host.clone()
    };
    let mut command = Command::new("/usr/bin/ssh");
    command.args([
        "-N",
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ConnectTimeout=6",
        "-o",
        "ServerAliveInterval=30",
        "-p",
        &config.port.to_string(),
        "-l",
        &config.user,
        "-L",
        &format!("127.0.0.1:{port}:{remote_host}:{}", profile.port),
    ]);
    if !config.identity_file.is_empty() {
        command.args(["-i", &config.identity_file]);
    }
    let mut child = command
        .args(["--", &config.host])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| Failure::new("ssh", error.to_string()))?;
    for _ in 0..70 {
        if child
            .try_wait()
            .map_err(|error| Failure::new("ssh", error.to_string()))?
            .is_some()
        {
            let output = child
                .wait_with_output()
                .await
                .map_err(|error| Failure::new("ssh", error.to_string()))?;
            return Err(Failure::new(
                "ssh",
                format!(
                    "Could not open the SSH tunnel. {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return Ok((port, child));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(Failure::new(
        "ssh",
        "The SSH tunnel timed out. Check the host, SSH agent, and known_hosts.",
    ))
}

pub(super) fn quote(engine: Engine, identifier: &str) -> String {
    let delimiter = if engine == Engine::Mysql { '`' } else { '"' };
    format!(
        "{delimiter}{}{delimiter}",
        identifier.replace(delimiter, &format!("{delimiter}{delimiter}"))
    )
}

pub(super) fn table_name(engine: Engine, object: &Object) -> String {
    format!(
        "{}.{}",
        quote(engine, &object.namespace),
        quote(engine, &object.name)
    )
}

pub(super) fn browse_statement(
    engine: Engine,
    object: &Object,
    options: &Browse,
    columns: &[Column],
    extra_projection: Vec<String>,
) -> Result<String> {
    let table = table_name(engine, object);
    let checked = |name: &str| {
        columns
            .iter()
            .find(|column| column.name == name)
            .map(|column| format!("source.{}", quote(engine, &column.name)))
            .ok_or_else(|| Failure::new("validation", "The column no longer exists."))
    };
    let filter = match (&options.filter_column, &options.filter_value) {
        (Some(name), Some(_)) => {
            let name = checked(name)?;
            match engine {
                Engine::Mysql => {
                    format!(" WHERE LOCATE(LOWER(?), LOWER(CAST({name} AS CHAR))) > 0")
                }
                Engine::Sqlite => {
                    format!(" WHERE instr(lower(CAST({name} AS TEXT)), lower(?)) > 0")
                }
                _ => format!(" WHERE strpos(lower(CAST({name} AS TEXT)), lower($1)) > 0"),
            }
        }
        _ => String::new(),
    };
    let mut order = Vec::new();
    if let Some(name) = options.sort.as_deref() {
        order.push(format!(
            "{} {}",
            checked(name)?,
            if options.descending { "DESC" } else { "ASC" }
        ));
    }
    for column in columns
        .iter()
        .filter(|column| column.primary && Some(&column.name) != options.sort.as_ref())
    {
        order.push(format!("source.{}", quote(engine, &column.name)));
    }
    let order = if order.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", order.join(", "))
    };
    let projection = columns
        .iter()
        .map(|column| {
            let name = quote(engine, &column.name);
            if engine == Engine::Postgres && !pg_native_value(&column.data_type) {
                format!("source.{name}::text AS {name}")
            } else {
                format!("source.{name}")
            }
        })
        .chain(extra_projection)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        "SELECT {projection} FROM {table} AS source{filter}{order} LIMIT {} OFFSET {}",
        PAGE_SIZE + 1,
        options.offset
    ))
}

fn pg_native_value(data_type: &str) -> bool {
    if data_type.ends_with("[]") {
        return false;
    }
    let kind = data_type.split('(').next().unwrap_or(data_type);
    matches!(
        kind,
        "boolean"
            | "smallint"
            | "integer"
            | "bigint"
            | "real"
            | "double precision"
            | "numeric"
            | "character"
            | "character varying"
            | "text"
            | "json"
            | "jsonb"
            | "uuid"
            | "date"
            | "time without time zone"
            | "timestamp without time zone"
            | "timestamp with time zone"
            | "bytea"
    )
}

pub(super) fn column(name: &str, data_type: &str) -> Column {
    Column {
        name: name.into(),
        data_type: data_type.into(),
        nullable: true,
        primary: false,
        description: None,
    }
}

fn pg_value(row: &PgRow, index: usize) -> Value {
    if row.try_get_raw(index).is_ok_and(|value| value.is_null()) {
        return Value::Null;
    }
    let kind = row.columns()[index].type_info().name();
    macro_rules! read {
        ($kind:ty) => {
            row.try_get::<$kind, _>(index)
                .ok()
                .map(|value| json!(value))
        };
    }
    macro_rules! text {
        ($kind:ty) => {
            row.try_get::<$kind, _>(index)
                .ok()
                .map(|value| json!(value.to_string()))
        };
    }
    let value = match kind {
        "BOOL" => read!(bool),
        "INT2" => read!(i16),
        "INT4" => read!(i32),
        "INT8" => text!(i64),
        "FLOAT4" => read!(f32),
        "FLOAT8" => read!(f64),
        "NUMERIC" => text!(sqlx::types::BigDecimal),
        "UUID" => text!(uuid::Uuid),
        "DATE" => text!(chrono::NaiveDate),
        "TIME" => text!(chrono::NaiveTime),
        "TIMESTAMP" => text!(chrono::NaiveDateTime),
        "TIMESTAMPTZ" => text!(chrono::DateTime<chrono::Utc>),
        "JSON" | "JSONB" => read!(Value),
        "BYTEA" => row
            .try_get::<Vec<u8>, _>(index)
            .ok()
            .map(|bytes| json!(STANDARD.encode(bytes))),
        _ => None,
    };
    value
        .or_else(|| {
            row.try_get_unchecked::<String, _>(index)
                .ok()
                .map(Value::String)
        })
        .unwrap_or_else(|| json!(format!("[{kind}]")))
}

fn mysql_value(row: &MySqlRow, index: usize) -> Value {
    if row.try_get_raw(index).is_ok_and(|value| value.is_null()) {
        return Value::Null;
    }
    let kind = row.columns()[index].type_info().name();
    macro_rules! text {
        ($kind:ty) => {
            row.try_get::<$kind, _>(index)
                .ok()
                .map(|value| json!(value.to_string()))
        };
    }
    macro_rules! read {
        ($kind:ty) => {
            row.try_get::<$kind, _>(index)
                .ok()
                .map(|value| json!(value))
        };
    }
    let value = match kind {
        "BOOLEAN" => read!(bool),
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" => read!(i32),
        "TINYINT UNSIGNED" | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED" | "INT UNSIGNED" => {
            read!(u32)
        }
        "BIGINT" => text!(i64),
        "BIGINT UNSIGNED" => text!(u64),
        "FLOAT" => read!(f32),
        "DOUBLE" => read!(f64),
        "DECIMAL" => text!(sqlx::types::BigDecimal),
        "DATE" => text!(chrono::NaiveDate),
        "TIME" => text!(sqlx::mysql::types::MySqlTime),
        "DATETIME" => text!(chrono::NaiveDateTime),
        "TIMESTAMP" => text!(chrono::DateTime<chrono::Utc>),
        "JSON" => read!(Value),
        _ => None,
    };
    value
        .or_else(|| {
            row.try_get_unchecked::<String, _>(index)
                .ok()
                .map(Value::String)
        })
        .or_else(|| {
            row.try_get_unchecked::<Vec<u8>, _>(index)
                .ok()
                .map(|bytes| json!(STANDARD.encode(bytes)))
        })
        .unwrap_or_else(|| json!(format!("[{kind}]")))
}

#[async_trait]
impl Connector for Sql {
    async fn pg_catalog(&self, editor: &admin::PgEditor) -> Result<admin::PgCatalog> {
        let Pool::Postgres(pool) = &self.pool else {
            return Err(Failure::new(
                "validation",
                "PostgreSQL connection required.",
            ));
        };
        super::pg_admin::catalog(pool, editor).await
    }

    async fn pg_apply(
        &self,
        editor: &admin::PgEditor,
        catalog: &admin::PgCatalog,
        plan: &admin::PgPlan,
        password: &str,
    ) -> Result<()> {
        let Pool::Postgres(pool) = &self.pool else {
            return Err(Failure::new(
                "validation",
                "PostgreSQL connection required.",
            ));
        };
        super::pg_admin::apply(pool, editor, catalog, plan, password).await
    }

    async fn close_database(&self) {
        if let Pool::Postgres(pool) = &self.pool {
            pool.close().await;
        }
    }

    async fn open_database(&self, name: &str) -> Result<Arc<dyn Connector>> {
        let Pool::Postgres(pool) = &self.pool else {
            return Err(Failure::new("validation", "Select a PostgreSQL server."));
        };
        if !self.server || name.is_empty() {
            return Err(Failure::new(
                "validation",
                "Select a database on this server.",
            ));
        }
        let options = pool.connect_options();
        let target = if options.get_database() == Some(name) {
            pool.clone()
        } else {
            Self::postgres_pool((*options).clone().database(name)).await?
        };
        Ok(Arc::new(Self {
            pool: Pool::Postgres(target),
            _tunnel: self._tunnel.clone(),
            server: false,
        }))
    }

    async fn namespaces(&self) -> Result<Vec<Namespace>> {
        let names = match &self.pool {
            Pool::Postgres(pool) if self.server => sqlx::query_scalar(
                "SELECT datname::text FROM pg_catalog.pg_database
                 WHERE datallowconn AND NOT datistemplate
                   AND pg_catalog.has_database_privilege(oid, 'CONNECT')
                 ORDER BY datname",
            ).fetch_all(pool).await,
            Pool::Postgres(pool) => sqlx::query_scalar("SELECT schema_name::text FROM information_schema.schemata WHERE schema_name NOT IN ('pg_catalog', 'information_schema') AND left(schema_name, 3) <> 'pg_' ORDER BY schema_name").fetch_all(pool).await,
            Pool::Mysql(pool) => sqlx::query("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') ORDER BY SCHEMA_NAME").try_map(|row: MySqlRow| row.try_get_unchecked(0)).fetch_all(pool).await,
        }.map_err(sql_error)?;
        Ok(names
            .into_iter()
            .map(|name| Namespace {
                name,
                location: None,
            })
            .collect())
    }

    async fn objects(&self, namespace: &Namespace) -> Result<Vec<Object>> {
        let objects: Vec<(String, String)> = match &self.pool {
            Pool::Postgres(pool) => sqlx::query_as("SELECT c.relname::text, CASE c.relkind WHEN 'v' THEN 'view' WHEN 'm' THEN 'materialized view' ELSE 'table' END FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relkind IN ('r','p','v','m','f') ORDER BY c.relname").bind(&namespace.name).fetch_all(pool).await,
            Pool::Mysql(pool) => sqlx::query("SELECT TABLE_NAME, CASE WHEN TABLE_TYPE='VIEW' THEN 'view' ELSE 'table' END FROM information_schema.TABLES WHERE TABLE_SCHEMA=? ORDER BY TABLE_NAME").bind(&namespace.name).try_map(|row: MySqlRow| Ok((row.try_get_unchecked(0)?, row.try_get_unchecked(1)?))).fetch_all(pool).await,
        }.map_err(sql_error)?;
        Ok(objects
            .into_iter()
            .map(|(name, kind)| Object {
                namespace: namespace.name.clone(),
                name,
                kind,
                location: None,
            })
            .collect())
    }

    async fn design(&self, object: &Object) -> Result<Design> {
        use super::relational_design;
        match &self.pool {
            Pool::Postgres(pool) => {
                relational_design::postgres(&mut *pool.acquire().await.map_err(sql_error)?, object)
                    .await
            }
            Pool::Mysql(pool) => {
                relational_design::mysql(&mut *pool.acquire().await.map_err(sql_error)?, object)
                    .await
            }
        }
    }

    async fn preview_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
    ) -> Result<SchemaPreview> {
        super::relational_design::plan(self.engine(), object, &self.design(object).await?, change)
    }

    async fn apply_schema(
        &self,
        object: &Object,
        change: &SchemaChange,
        approved: &SchemaPreview,
    ) -> Result<()> {
        use super::relational_design;
        match &self.pool {
            Pool::Postgres(pool) => {
                let mut tx = pool.begin().await.map_err(sql_error)?;
                let lock = format!(
                    "LOCK TABLE {} IN ACCESS EXCLUSIVE MODE",
                    table_name(self.engine(), object)
                );
                sqlx::query(&lock)
                    .execute(&mut *tx)
                    .await
                    .map_err(sql_error)?;
                let design = relational_design::postgres(&mut tx, object).await?;
                let preview = relational_design::plan(self.engine(), object, &design, change)?;
                preview.check(approved)?;
                for statement in &preview.statements {
                    sqlx::query(statement)
                        .execute(&mut *tx)
                        .await
                        .map_err(sql_error)?;
                }
                tx.commit().await.map_err(sql_error)
            }
            Pool::Mysql(pool) => {
                let mut connection = pool.acquire().await.map_err(sql_error)?;
                let design = relational_design::mysql(&mut connection, object).await?;
                let preview = relational_design::plan(self.engine(), object, &design, change)?;
                preview.check(approved)?;
                sqlx::query(&preview.statements[0])
                    .execute(&mut *connection)
                    .await
                    .map_err(sql_error)?;
                Ok(())
            }
        }
    }

    async fn browse(&self, object: &Object, options: Browse) -> Result<Page> {
        let start = Instant::now();
        let columns = self.browse_columns(object).await?;
        let engine = self.engine();
        let target = self.write_target(object).await?.map(|(target, _)| target);
        let projection =
            target
                .as_ref()
                .map(|target| {
                    let mut projection = target.keys.clone();
                    if engine == Engine::Postgres {
                        // Pack exact edit values so wide tables stay below PostgreSQL's column limit.
                        let values = target
                            .columns
                            .iter()
                            .map(|(name, _)| format!("source.{}::text", quote(engine, name)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        projection.push(format!("ARRAY[{values}]::text[]"));
                    } else {
                        projection.extend(target.columns.iter().map(|(name, _)| {
                            format!("CAST(source.{} AS CHAR)", quote(engine, name))
                        }));
                    }
                    projection
                })
                .unwrap_or_default();
        let sql = browse_statement(engine, object, &options, &columns, projection)?;
        let filter = options.filter_column.and(options.filter_value);
        let (rows, has_more, row_writes) = match &self.pool {
            Pool::Postgres(pool) => {
                let mut query = sqlx::query(&sql);
                if let Some(value) = filter {
                    query = query.bind(value);
                }
                let mut results = query.fetch_all(pool).await.map_err(sql_error)?;
                let has_more = results.len() > PAGE_SIZE;
                results.truncate(PAGE_SIZE);
                let row_writes = target
                    .as_ref()
                    .map(|target| {
                        target.read(&results, columns.len(), |row, index| row.try_get(index))
                    })
                    .transpose()
                    .map_err(sql_error)?;
                let rows = results
                    .iter()
                    .map(|row| {
                        (0..columns.len())
                            .map(|index| pg_value(row, index))
                            .collect()
                    })
                    .collect();
                (rows, has_more, row_writes)
            }
            Pool::Mysql(pool) => {
                let mut query = sqlx::query(&sql);
                if let Some(value) = filter {
                    query = query.bind(value);
                }
                let mut results = query.fetch_all(pool).await.map_err(sql_error)?;
                let has_more = results.len() > PAGE_SIZE;
                results.truncate(PAGE_SIZE);
                let row_writes = target
                    .as_ref()
                    .map(|target| {
                        target.read(&results, columns.len(), |row, start| {
                            // MySQL can label CAST(... AS CHAR) from JSON or long text as BLOB.
                            (start..row.len())
                                .map(|index| row.try_get_unchecked(index))
                                .collect()
                        })
                    })
                    .transpose()
                    .map_err(sql_error)?;
                let rows = results
                    .iter()
                    .map(|row| {
                        (0..columns.len())
                            .map(|index| mysql_value(row, index))
                            .collect()
                    })
                    .collect();
                (rows, has_more, row_writes)
            }
        };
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
        let (target, conditions) = self.write_target(object).await?.ok_or_else(|| {
            Failure::new("unsupported", "This table does not support editing rows.")
        })?;
        target.validate_key(key)?;
        let engine = self.engine();
        let table = table_name(engine, object);
        let source = if engine == Engine::Postgres {
            " AS source"
        } else {
            ""
        };
        let (statement, value) = match change {
            RowChange::Delete => (format!("DELETE FROM {table}{source}"), None),
            RowChange::Update { column, value } => {
                let kind = target.column_type(column)?;
                let parameter = if engine == Engine::Postgres {
                    format!("($1::text)::{kind}")
                } else {
                    "?".into()
                };
                (
                    format!(
                        "UPDATE {table}{source} SET {} = {parameter}",
                        quote(engine, column)
                    ),
                    Some(value),
                )
            }
        };
        match &self.pool {
            Pool::Postgres(pool) => {
                let i = usize::from(value.is_some()) + 1;
                let sql = format!(
                    "{statement} WHERE source.tableoid = ${i}::text::oid
                    AND source.ctid = ${}::text::tid AND source.xmin = ${}::text::xid",
                    i + 1,
                    i + 2
                );
                let mut query = sqlx::query(&sql);
                if let Some(value) = value {
                    query = query.bind(value.as_deref());
                }
                for part in key {
                    query = query.bind(part);
                }
                let mut transaction = pool.begin().await.map_err(sql_error)?;
                let result = query.execute(&mut *transaction).await.map_err(sql_error)?;
                check_affected(result.rows_affected())?;
                transaction.commit().await.map_err(sql_error)
            }
            Pool::Mysql(pool) => {
                let predicate = conditions.join(" AND ");
                let sql = format!("{statement} WHERE {predicate}");
                let mut query = sqlx::query(&sql);
                if let Some(value) = value {
                    query = query.bind(value.as_deref());
                }
                for part in key {
                    query = query.bind(part);
                }
                let mut transaction = pool.begin().await.map_err(sql_error)?;
                let result = query.execute(&mut *transaction).await.map_err(sql_error)?;
                check_affected(result.rows_affected())?;
                transaction.commit().await.map_err(sql_error)
            }
        }
    }

    async fn query(
        &self,
        sql: &str,
        _location: Option<&str>,
        operation: &Operation,
    ) -> Result<Page> {
        let start = Instant::now();
        async fn collect_pg(pool: &PgPool, sql: &str, operation: &Operation) -> Result<Page> {
            let mut conn = pool.acquire().await.map_err(sql_error)?;
            conn.close_on_drop();
            let pid = sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *conn)
                .await
                .map_err(sql_error)?;
            *operation.target.lock().await = Some(CancelTarget::Postgres(pid));
            let result = async {
                let mut stream = sqlx::raw_sql(sql).fetch_many(&mut *conn);
                let mut result = Page::default();
                let mut next_set = false;
                while let Some(item) = stream.try_next().await.map_err(sql_error)? {
                    match item {
                        Either::Left(count) => {
                            result.affected =
                                Some(result.affected.unwrap_or(0) + count.rows_affected());
                            next_set = true;
                        }
                        Either::Right(row) => {
                            if next_set {
                                result.columns.clear();
                                result.rows.clear();
                                result.has_more = false;
                                next_set = false;
                            }
                            if result.columns.is_empty() {
                                result.columns = row
                                    .columns()
                                    .iter()
                                    .map(|field| column(field.name(), field.type_info().name()))
                                    .collect();
                            }
                            if result.rows.len() < QUERY_LIMIT {
                                result.rows.push(
                                    (0..row.len()).map(|index| pg_value(&row, index)).collect(),
                                );
                            } else {
                                result.has_more = true;
                            }
                        }
                    }
                }
                Ok::<Page, Failure>(result)
            }
            .await;
            *operation.target.lock().await = None;
            let mut output = result?;
            if output.columns.is_empty()
                && sql.trim_start().to_ascii_uppercase().starts_with("SELECT")
            {
                if let Ok(metadata) = conn.describe(sql).await {
                    output.columns = metadata
                        .columns()
                        .iter()
                        .map(|field| column(field.name(), field.type_info().name()))
                        .collect();
                }
            }
            Ok(output)
        }
        async fn collect_mysql(pool: &MySqlPool, sql: &str, operation: &Operation) -> Result<Page> {
            let mut conn = pool.acquire().await.map_err(sql_error)?;
            conn.close_on_drop();
            let pid = sqlx::query_scalar("SELECT CONNECTION_ID()")
                .fetch_one(&mut *conn)
                .await
                .map_err(sql_error)?;
            *operation.target.lock().await = Some(CancelTarget::Mysql(pid));
            let result = async {
                let mut stream = sqlx::raw_sql(sql).fetch_many(&mut *conn);
                let mut result = Page::default();
                let mut next_set = false;
                while let Some(item) = stream.try_next().await.map_err(sql_error)? {
                    match item {
                        Either::Left(count) => {
                            result.affected =
                                Some(result.affected.unwrap_or(0) + count.rows_affected());
                            next_set = true;
                        }
                        Either::Right(row) => {
                            if next_set {
                                result.columns.clear();
                                result.rows.clear();
                                result.has_more = false;
                                next_set = false;
                            }
                            if result.columns.is_empty() {
                                result.columns = row
                                    .columns()
                                    .iter()
                                    .map(|field| column(field.name(), field.type_info().name()))
                                    .collect();
                            }
                            if result.rows.len() < QUERY_LIMIT {
                                result.rows.push(
                                    (0..row.len())
                                        .map(|index| mysql_value(&row, index))
                                        .collect(),
                                );
                            } else {
                                result.has_more = true;
                            }
                        }
                    }
                }
                Ok::<Page, Failure>(result)
            }
            .await;
            *operation.target.lock().await = None;
            let mut output = result?;
            if output.columns.is_empty()
                && sql.trim_start().to_ascii_uppercase().starts_with("SELECT")
            {
                if let Ok(metadata) = conn.describe(sql).await {
                    output.columns = metadata
                        .columns()
                        .iter()
                        .map(|field| column(field.name(), field.type_info().name()))
                        .collect();
                }
            }
            Ok(output)
        }
        let mut data = match &self.pool {
            Pool::Postgres(pool) => collect_pg(pool, sql, operation).await?,
            Pool::Mysql(pool) => collect_mysql(pool, sql, operation).await?,
        };
        data.elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(data)
    }

    async fn cancel(&self, target: &CancelTarget) -> Result<()> {
        match (&self.pool, target) {
            (Pool::Postgres(pool), CancelTarget::Postgres(pid)) => {
                let mut control =
                    tokio::time::timeout(Duration::from_secs(8), pool.connect_options().connect())
                        .await
                        .map_err(|_| {
                            Failure::new(
                                "network",
                                "Could not open a connection to cancel the query.",
                            )
                        })?
                        .map_err(sql_error)?;
                let cancelled: bool = sqlx::query_scalar("SELECT pg_cancel_backend($1)")
                    .bind(*pid)
                    .fetch_one(&mut control)
                    .await
                    .map_err(sql_error)?;
                if !cancelled {
                    return Err(Failure::new(
                        "cancel",
                        "The server could not cancel the query.",
                    ));
                }
            }
            (Pool::Mysql(pool), CancelTarget::Mysql(pid)) => {
                let mut control =
                    tokio::time::timeout(Duration::from_secs(8), pool.connect_options().connect())
                        .await
                        .map_err(|_| {
                            Failure::new(
                                "network",
                                "Could not open a connection to cancel the query.",
                            )
                        })?
                        .map_err(sql_error)?;
                let statement = format!("KILL QUERY {pid}");
                control
                    .execute(statement.as_str())
                    .await
                    .map_err(sql_error)?;
            }
            _ => return Err(Failure::new("cancel", "The query has already ended.")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn profile(engine: Engine, port: u16) -> Profile {
        Profile {
            id: uuid::Uuid::nil().to_string(),
            name: "Rowlark integration".into(),
            engine,
            environment: "local".into(),
            favorite: false,
            host: "127.0.0.1".into(),
            port,
            database: "rowlark".into(),
            user: if engine == Engine::Postgres {
                "postgres"
            } else {
                "root"
            }
            .into(),
            tls: if engine == Engine::Mysql {
                Tls::Required
            } else {
                Tls::Disabled
            },
            ca_file: String::new(),
            ssh: None,
            project: String::new(),
            billing_project: String::new(),
            location: String::new(),
            max_bytes_billed: String::new(),
            sqlite_path: String::new(),
            hooks: ConnectionHooks::default(),
        }
    }

    async fn exercise(engine: Engine, port_env: &str, cancel_sql: &'static str) {
        let port = std::env::var(port_env)
            .expect("fixture port")
            .parse()
            .expect("valid port");
        let target = profile(engine, port);
        let connection = Arc::new(Sql::connect(&target, "rowlark-test").await.unwrap());
        let schema = if engine == Engine::Postgres {
            "public"
        } else {
            "rowlark"
        };
        let namespace = connection
            .namespaces()
            .await
            .unwrap()
            .into_iter()
            .find(|namespace| namespace.name == schema)
            .expect("fixture namespace");
        let run = Operation::default();
        for source in [
            "DROP TABLE IF EXISTS smoke_rows",
            "CREATE TABLE smoke_rows (id BIGINT PRIMARY KEY, label VARCHAR(100), amount DECIMAL(20,4), flag BOOLEAN, payload JSON)",
            r#"INSERT INTO smoke_rows VALUES (9223372036854775807, 'Marina', 44.8877, TRUE, '{"active":true}'), (14, NULL, 0.0000, FALSE, NULL)"#,
        ] {
            connection.query(source, None, &run).await.unwrap();
        }
        check_query_permission_denied(&connection, &target).await;
        let object = connection
            .objects(&namespace)
            .await
            .unwrap()
            .into_iter()
            .find(|table| table.name == "smoke_rows")
            .unwrap();
        let data = connection.design(&object).await.unwrap();
        assert_eq!(data.columns.len(), 5);
        assert!(data.columns[0].column.primary);
        assert!(!data.indexes.is_empty());
        let page = connection
            .browse(
                &object,
                Browse {
                    filter_column: Some("label".into()),
                    filter_value: Some("mar".into()),
                    ..Browse::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0][0], "9223372036854775807");
        assert_eq!(page.rows[0][2], "44.8877");
        assert_eq!(page.rows[0][4], json!({"active": true}));
        let key = page.row_writes.unwrap().keys.remove(0).unwrap();
        let update = RowChange::Update {
            column: "label".into(),
            value: Some("O'Reilly ? $1".into()),
        };
        connection.mutate_row(&object, &key, &update).await.unwrap();
        let changed = connection.browse(&object, Browse::default()).await.unwrap();
        assert_eq!(changed.rows[0][1], Value::Null);
        assert_eq!(changed.rows[1][1], "O'Reilly ? $1");
        let stale = connection
            .mutate_row(&object, &key, &RowChange::Delete)
            .await;
        assert_eq!(stale.unwrap_err().code, "rowChanged");
        assert_eq!(
            connection
                .query("SELECT COUNT(*) AS items FROM smoke_rows", None, &run)
                .await
                .unwrap()
                .rows[0][0],
            "2"
        );
        assert_eq!(
            connection
                .query("SELECT label FROM smoke_rows WHERE id=14", None, &run)
                .await
                .unwrap()
                .rows[0][0],
            Value::Null
        );
        let last = connection
            .query(
                "SELECT 1 AS first; SELECT 2 AS second, 3 AS third",
                None,
                &run,
            )
            .await
            .unwrap();
        assert_eq!(last.columns[0].name, "second");
        assert_eq!(last.rows.len(), 1);
        assert_eq!(last.rows[0].len(), 2);

        let empty = connection
            .query("SELECT label FROM smoke_rows WHERE id=99", None, &run)
            .await
            .unwrap();
        assert_eq!(empty.columns[0].name, "label");

        let key = changed.row_writes.unwrap().keys.remove(1).unwrap();
        connection
            .mutate_row(&object, &key, &RowChange::Delete)
            .await
            .unwrap();
        assert_eq!(
            connection
                .browse(&object, Browse::default())
                .await
                .unwrap()
                .rows
                .len(),
            1
        );

        exercise_design(&connection, &object, engine).await;
        let operation = Arc::new(Operation::default());
        let query = tokio::spawn({
            let session = connection.clone();
            let operation = operation.clone();
            async move { session.query(cancel_sql, None, &operation).await }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while operation.target.lock().await.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("cancellable");
        tokio::time::sleep(Duration::from_millis(100)).await;
        {
            let target = operation.target.lock().await;
            connection.cancel(target.as_ref().unwrap()).await.unwrap();
        }
        let result = tokio::time::timeout(Duration::from_secs(3), query)
            .await
            .unwrap()
            .unwrap();
        match result {
            Err(error) => assert_eq!(error.code, "cancelled", "{error:?}"),
            Ok(page) if engine == Engine::Mysql => assert_eq!(page.rows, vec![vec![json!("1")]]),
            Ok(_) => panic!("PostgreSQL query continued after cancellation"),
        }
    }

    async fn check_query_permission_denied(connection: &Sql, target: &Profile) {
        let run = Operation::default();
        let (result, code) = if target.engine == Engine::Postgres {
            (
                connection
                    .query("SET ROLE pg_read_all_data; UPDATE smoke_rows SET label = label", None, &run)
                    .await,
                "42501",
            )
        } else {
            let suffix = uuid::Uuid::new_v4().simple().to_string();
            let user = format!("test_{}", &suffix[..12]);
            connection
                .query(
                    &format!("CREATE USER '{user}'@'%' IDENTIFIED BY 'rowlark-test'; GRANT SELECT ON rowlark.smoke_rows TO '{user}'@'%'"),
                    None,
                    &run,
                )
                .await
                .unwrap();
            let reader = Sql::connect(&Profile { user: user.clone(), ..target.clone() }, "rowlark-test")
                .await
                .unwrap();
            let result = reader.query("UPDATE smoke_rows SET label = label", None, &run).await;
            drop(reader);
            connection.query(&format!("DROP USER '{user}'@'%'"), None, &run).await.unwrap();
            (result, "1142")
        };
        let failure = result.err().expect("the database must reject the update");
        assert_eq!(failure.code, "permission");
        assert_eq!(failure.database_code.as_deref(), Some(code));
    }

    async fn exercise_design(connection: &Sql, object: &Object, engine: Engine) {
        async fn apply(connection: &Sql, object: &Object, change: &SchemaChange) -> SchemaPreview {
            let preview = connection.preview_schema(object, change).await.unwrap();
            connection
                .apply_schema(object, change, &preview)
                .await
                .unwrap();
            preview
        }
        let design = connection.design(object).await.unwrap();
        assert_eq!(design.columns.len(), 5);
        assert!(design
            .constraints
            .iter()
            .any(|key| key.kind == "Primary key"));
        assert!(!design.indexes[0].editable);
        let mut column = SchemaChange {
            section: SchemaSection::Columns,
            name: "odd field".into(),
            definition: "INT NOT NULL DEFAULT 7 COMMENT 'example, comment'".into(),
            column: Some(ColumnSettings {
                data_type: "integer".into(),
                nullable: false,
                default_sql: "7".into(),
                description: "example, comment".into(),
                extra: String::new(),
                using_sql: String::new(),
            }),
            ..SchemaChange::default()
        };
        let preview = apply(connection, object, &column).await;
        let design = connection.design(object).await.unwrap();
        let added = design
            .columns
            .iter()
            .find(|field| field.column.name == "odd field")
            .unwrap();
        assert_eq!(
            added.column.description.as_deref(),
            Some("example, comment")
        );
        assert_eq!(added.default_sql.as_deref(), Some("7"));
        assert!(!added.column.nullable);
        assert!(connection
            .apply_schema(object, &column, &preview)
            .await
            .is_err());
        column.original = Some("odd field".into());
        column.name = "renamed field".into();
        column.definition = "BIGINT DEFAULT 8".into();
        let settings = column.column.as_mut().unwrap();
        settings.data_type = "bigint".into();
        settings.nullable = true;
        settings.default_sql = "8".into();
        apply(connection, object, &column).await;

        let mut index = SchemaChange {
            section: SchemaSection::Indexes,
            name: "smoke_design_ix".into(),
            definition: format!("({})", quote(engine, "renamed field")),
            ..SchemaChange::default()
        };
        apply(connection, object, &index).await;
        index.original = Some(index.name.clone());
        index.kind = "Unique".into();
        apply(connection, object, &index).await;
        let mut check = SchemaChange {
            section: SchemaSection::Constraints,
            name: "smoke_design_check".into(),
            definition: format!("CHECK ({} >= 7)", quote(engine, "renamed field")),
            ..SchemaChange::default()
        };
        apply(connection, object, &check).await;
        check.original = Some(
            connection
                .design(object)
                .await
                .unwrap()
                .constraints
                .into_iter()
                .find(|constraint| constraint.name == check.name)
                .unwrap()
                .id,
        );
        check.definition = format!("CHECK ({} >= 0)", quote(engine, "renamed field"));
        apply(connection, object, &check).await;
        let design = connection.design(object).await.unwrap();
        assert!(design
            .indexes
            .iter()
            .any(|index| index.kind == "Unique" && index.name == "smoke_design_ix"));
        assert!(design
            .constraints
            .iter()
            .any(|check| check.kind == "Check" && check.name == "smoke_design_check"));

        check.drop = true;
        apply(connection, object, &check).await;
        index.drop = true;
        apply(connection, object, &index).await;
        column.original = Some(column.name.clone());
        column.drop = true;
        apply(connection, object, &column).await;
        assert_eq!(connection.design(object).await.unwrap().columns.len(), 5);
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL fixture"]
    async fn live_postgres() {
        exercise(
            Engine::Postgres,
            "ROWLARK_TEST_POSTGRES_PORT",
            "SELECT pg_sleep(15)",
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "requires an isolated MySQL fixture"]
    async fn live_mysql() {
        exercise(
            Engine::Mysql,
            "ROWLARK_TEST_MYSQL_PORT",
            "SELECT SLEEP(15) AS interrupted",
        )
        .await;
    }
}

#[cfg(test)]
mod pg_admin_tests {
    use super::*;
    use admin::*;
    use sqlx::Connection;

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL fixture"]
    async fn live_postgres_admin() {
        let port = std::env::var("ROWLARK_TEST_POSTGRES_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let options = PgConnectOptions::new()
            .host("127.0.0.1")
            .port(port)
            .database("postgres")
            .username("postgres")
            .password("rowlark-test");
        let pool = Sql::postgres_pool(options.clone()).await.unwrap();
        let client = Sql {
            pool: Pool::Postgres(pool),
            _tunnel: None,
            server: true,
        };
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let role = format!("user \"{suffix}");
        let db = format!("db/{suffix}");
        let password = "h'\\;test";
        let catalog = client.pg_catalog(&PgEditor::User(None)).await.unwrap();
        let mut draft = catalog.draft(PgEditor::User(None)).unwrap();
        draft.name = role.clone();
        let plan = draft.plan(&catalog, password, false).unwrap();
        assert!(!plan.preview().contains(password));
        client
            .pg_apply(&draft.editor, &catalog, &plan, password)
            .await
            .unwrap();
        assert!(
            client
                .pg_apply(&draft.editor, &catalog, &plan, password)
                .await
                .is_err()
        );
        let editor = PgEditor::Database(None);
        let catalog = client.pg_catalog(&editor).await.unwrap();
        let mut draft = catalog.draft(editor).unwrap();
        draft.name = db.clone();
        for row in &mut draft.rows {
            row.owner = row.role == role;
            if row.role.is_empty() {
                row.selected = 0;
            }
        }
        client
            .pg_apply(
                &draft.editor,
                &catalog,
                &draft.plan(&catalog, "", false).unwrap(),
                "",
            )
            .await
            .unwrap();
        let login = options
            .clone()
            .database(&db)
            .username(&role)
            .password(password)
            .connect()
            .await
            .unwrap();
        login.close().await.unwrap();
        let editor = PgEditor::User(Some(role.clone()));
        let catalog = client.pg_catalog(&editor).await.unwrap();
        let mut draft = catalog.draft(editor).unwrap();
        assert!(
            draft
                .rows
                .iter()
                .any(|r| r.owner && r.target == PgTarget::Database(db.clone()))
        );
        let row = draft
            .rows
            .iter_mut()
            .find(|r| r.target == PgTarget::Database("rowlark".into()))
            .unwrap();
        row.selected |= 2;
        draft.flags[1] = true;
        client
            .pg_apply(
                &draft.editor,
                &catalog,
                &draft.plan(&catalog, "", false).unwrap(),
                "",
            )
            .await
            .unwrap();
        let editor = PgEditor::Database(Some("rowlark".into()));
        let catalog = client.pg_catalog(&editor).await.unwrap();
        let mut draft = catalog.draft(editor).unwrap();
        let row = draft.rows.iter_mut().find(|r| r.role == role).unwrap();
        assert_eq!(row.rights.direct & 2, 2);
        row.selected &= !2;
        client
            .pg_apply(
                &draft.editor,
                &catalog,
                &draft.plan(&catalog, "", false).unwrap(),
                "",
            )
            .await
            .unwrap();
        let mut conn = options.clone().database(&db).connect().await.unwrap();
        sqlx::query("CREATE TABLE public.sample(id integer)")
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        let editor = PgEditor::Objects {
            db: db.clone(),
            role: role.clone(),
        };
        let catalog = client.pg_catalog(&editor).await.unwrap();
        let mut draft = catalog.draft(editor).unwrap();
        draft
            .rows
            .iter_mut()
            .find(|r| matches!(r.target, PgTarget::Table(..)))
            .unwrap()
            .selected |= 1;
        client
            .pg_apply(
                &draft.editor,
                &catalog,
                &draft.plan(&catalog, "", false).unwrap(),
                "",
            )
            .await
            .unwrap();
        let updated = client.pg_catalog(&draft.editor).await.unwrap();
        assert!(
            updated
                .objects
                .iter()
                .any(|(_, t, r)| matches!(t, PgTarget::Table(..)) && r.direct & 1 == 1)
        );
        // A table reader cannot grant itself UPDATE. PostgreSQL may only warn.
        let limited = Sql {
            pool: Pool::Postgres(
                Sql::postgres_pool(
                    options
                        .clone()
                        .database(&db)
                        .username(&role)
                        .password(password),
                )
                .await
                .unwrap(),
            ),
            _tunnel: None,
            server: false,
        };
        let filtered = limited.pg_catalog(&draft.editor).await.unwrap();
        let mut denied = filtered.draft(draft.editor.clone()).unwrap();
        denied
            .rows
            .iter_mut()
            .find(|r| matches!(r.target, PgTarget::Table(..)))
            .unwrap()
            .selected |= 4;
        let error = limited
            .pg_apply(
                &denied.editor,
                &filtered,
                &denied.plan(&filtered, "", false).unwrap(),
                "",
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "permission");
        limited.close_database().await;

        let editor = PgEditor::User(Some(role.clone()));
        let catalog = client.pg_catalog(&editor).await.unwrap();
        let mut draft = catalog.draft(editor).unwrap();
        draft.name.push_str("_new");
        let role = draft.name.clone();
        let new_password = "changed password";
        client
            .pg_apply(
                &draft.editor,
                &catalog,
                &draft.plan(&catalog, new_password, false).unwrap(),
                new_password,
            )
            .await
            .unwrap();
        options
            .database(&db)
            .username(&role)
            .password(new_password)
            .connect()
            .await
            .unwrap()
            .close()
            .await
            .unwrap();

        let editor = PgEditor::Database(Some(db.clone()));
        let catalog = client.pg_catalog(&editor).await.unwrap();
        let mut draft = catalog.draft(editor).unwrap();
        draft.name.push_str("_new");
        draft.limit = "10".into();
        for row in &mut draft.rows {
            row.owner = row.role == "postgres";
        }
        client
            .pg_apply(
                &draft.editor,
                &catalog,
                &draft.plan(&catalog, "", false).unwrap(),
                "",
            )
            .await
            .unwrap();
        let after = client
            .pg_catalog(&PgEditor::Database(Some(draft.name.clone())))
            .await
            .unwrap();
        assert!(
            after
                .databases
                .iter()
                .any(|d| d.name == draft.name && d.owner == "postgres" && d.limit == 10)
        );
        for editor in [
            PgEditor::Database(Some(draft.name)),
            PgEditor::User(Some(role)),
        ] {
            let catalog = client.pg_catalog(&editor).await.unwrap();
            let draft = catalog.draft(editor).unwrap();
            client
                .pg_apply(
                    &draft.editor,
                    &catalog,
                    &draft.plan(&catalog, "", true).unwrap(),
                    "",
                )
                .await
                .unwrap();
        }
    }
}
