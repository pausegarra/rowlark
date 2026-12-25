use super::{
    super::domain::{Failure, Result, admin::*},
    sql::sql_error,
};
use sqlx::{ConnectOptions, Connection, PgConnection, PgPool, Row};
use std::time::Duration;

async fn connect(pool: &PgPool, editor: &PgEditor) -> Result<PgConnection> {
    // Don't inherit SET ROLE, search_path or open transactions from the SQL editor.
    let mut options = (*pool.connect_options()).clone();
    if let PgEditor::Objects { db, .. } = editor {
        options = options.database(db);
    }
    let mut conn = tokio::time::timeout(Duration::from_secs(8), options.connect())
        .await
        .map_err(|_| Failure::new("network", "Timed out opening the administration session."))?
        .map_err(sql_error)?;
    sqlx::query("SET search_path = pg_catalog")
        .execute(&mut conn)
        .await
        .map_err(sql_error)?;
    Ok(conn)
}

pub async fn catalog(pool: &PgPool, editor: &PgEditor) -> Result<PgCatalog> {
    read(&mut connect(pool, editor).await?, editor)
        .await
        .map_err(sql_error)
}

fn rights(names: &[&str], direct: Vec<String>, effective: Vec<bool>) -> Rights {
    let mut rights = Rights::default();
    for (i, name) in names.iter().enumerate() {
        if direct.iter().any(|entry| entry == name) {
            rights.direct |= 1 << i;
        }
        if effective[i] {
            rights.effective |= 1 << i;
        }
    }
    rights
}

async fn read(conn: &mut PgConnection, editor: &PgEditor) -> sqlx::Result<PgCatalog> {
    let (current_db, current_user) =
        sqlx::query_as("SELECT current_database()::text, current_user::text")
            .fetch_one(&mut *conn)
            .await?;
    let mut catalog = PgCatalog {
        current_db,
        current_user,
        ..Default::default()
    };
    if let PgEditor::Objects { role, .. } = editor {
        let oid: i64 = sqlx::query_scalar("SELECT oid::bigint FROM pg_roles WHERE rolname = $1")
            .bind(role)
            .fetch_one(&mut *conn)
            .await?;
        catalog.object_role_oid = Some(oid);
        let rows = sqlx::query(
            "SELECT n.oid::bigint, n.nspname::text,
                ARRAY(SELECT privilege_type FROM aclexplode(coalesce(n.nspacl, acldefault('n', n.nspowner))) WHERE grantee=$1::oid),
                ARRAY[has_schema_privilege($1::oid,n.oid,'USAGE'),has_schema_privilege($1::oid,n.oid,'CREATE')]
             FROM pg_namespace n WHERE left(n.nspname,3) <> 'pg_' AND n.nspname <> 'information_schema'
             ORDER BY n.nspname"
        ).bind(oid).fetch_all(&mut *conn).await?;
        for row in rows {
            catalog.objects.push((
                row.try_get(0)?,
                PgTarget::Schema(row.try_get(1)?),
                rights(&SCHEMA_RIGHTS, row.try_get(2)?, row.try_get(3)?),
            ));
        }
        let rows = sqlx::query(
            "SELECT c.oid::bigint, n.nspname::text, c.relname::text,
                ARRAY(SELECT privilege_type FROM aclexplode(coalesce(c.relacl, acldefault('r', c.relowner))) WHERE grantee=$1::oid),
                ARRAY[has_table_privilege($1::oid,c.oid,'SELECT'),has_table_privilege($1::oid,c.oid,'INSERT'),
                      has_table_privilege($1::oid,c.oid,'UPDATE'),has_table_privilege($1::oid,c.oid,'DELETE')]
             FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
             WHERE c.relkind IN ('r','p','v','m','f') AND left(n.nspname,3) <> 'pg_' AND n.nspname <> 'information_schema'
             ORDER BY n.nspname,c.relname"
        ).bind(oid).fetch_all(&mut *conn).await?;
        for row in rows {
            catalog.objects.push((
                row.try_get(0)?,
                PgTarget::Table(row.try_get(1)?, row.try_get(2)?),
                rights(&TABLE_RIGHTS, row.try_get(3)?, row.try_get(4)?),
            ));
        }
        return Ok(catalog);
    }
    let rows = sqlx::query(
        "SELECT oid::bigint,rolname::text,rolcanlogin,rolcreatedb,rolcreaterole,rolsuper
        FROM pg_roles WHERE left(rolname,3) <> 'pg_' ORDER BY rolname",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        catalog.roles.push(PgRole {
            oid: row.try_get(0)?,
            name: row.try_get(1)?,
            flags: [row.try_get(2)?, row.try_get(3)?, row.try_get(4)?],
            superuser: row.try_get(5)?,
        });
    }
    let rows = sqlx::query(
        "SELECT oid::bigint,datname::text,pg_get_userbyid(datdba)::text,datconnlimit
        FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY datname",
    )
    .fetch_all(&mut *conn)
    .await?;
    for row in rows {
        catalog.databases.push(PgDatabase {
            oid: row.try_get(0)?,
            name: row.try_get(1)?,
            owner: row.try_get(2)?,
            limit: row.try_get(3)?,
        });
    }
    if matches!(editor, PgEditor::Database(None)) {
        return Ok(catalog);
    }
    let rows = sqlx::query(
        "WITH principals AS (
            SELECT oid,rolname::text AS name FROM pg_roles WHERE left(rolname,3) <> 'pg_'
            UNION ALL SELECT 0::oid,''::text
         )
         SELECT d.datname::text,p.name,
           ARRAY(SELECT privilege_type FROM aclexplode(coalesce(d.datacl,acldefault('d',d.datdba))) WHERE grantee=p.oid),
           CASE WHEN p.oid=0 THEN ARRAY[false,false,false] ELSE
           ARRAY[has_database_privilege(p.oid,d.oid,'CONNECT'),has_database_privilege(p.oid,d.oid,'CREATE'),
                 has_database_privilege(p.oid,d.oid,'TEMPORARY')] END
         FROM pg_database d CROSS JOIN principals p WHERE NOT d.datistemplate AND d.datallowconn
           AND ($1::text IS NULL OR d.datname=$1) AND ($2::text IS NULL OR p.name=$2 OR p.oid=0)"
    ).bind(match editor { PgEditor::Database(db) => db.as_deref(), _ => None })
     .bind(match editor { PgEditor::User(role) => Some(role.as_deref().unwrap_or("")), _ => None })
     .fetch_all(&mut *conn).await?;
    for row in rows {
        catalog.access.insert(
            (row.try_get(0)?, row.try_get(1)?),
            rights(&DATABASE_RIGHTS, row.try_get(2)?, row.try_get(3)?),
        );
    }
    Ok(catalog)
}

pub async fn apply(
    pool: &PgPool,
    editor: &PgEditor,
    catalog: &PgCatalog,
    plan: &PgPlan,
    password: &str,
) -> Result<()> {
    let mut conn = connect(pool, editor).await?;
    if &read(&mut conn, editor).await.map_err(sql_error)? != catalog {
        return Err(Failure::new(
            "stale",
            "The catalog changed. Reopen this editor and review the current permissions.",
        ));
    }
    let mut statements = plan.statements.iter();
    // CREATE/DROP DATABASE cannot run inside a transaction.
    if plan.standalone {
        sqlx::query(statements.next().unwrap())
            .execute(&mut conn)
            .await
            .map_err(sql_error)?;
    }
    if plan.standalone && statements.len() == 0 {
        return Ok(());
    }
    let result = async {
        let mut tx = conn.begin().await.map_err(sql_error)?;
        for sql in statements {
            sqlx::query(sql).execute(&mut *tx).await.map_err(sql_error)?;
        }
        if let Some(sql) = plan.password_sql(password) {
            sqlx::query(&sql).execute(&mut *tx).await.map_err(|_| Failure::new("password",
                "PostgreSQL rejected the password change. Check the role, password policy and your privileges."))?;
        }
        // GRANT and REVOKE may report only a warning when the grantor lacks rights.
        if !plan.checks.is_empty() {
            let after = read(&mut tx, &plan.after).await.map_err(sql_error)?;
            for check in &plan.checks {
                let actual = match &check.target {
                    PgTarget::Database(db) => after.access.get(&(db.clone(),check.role.clone())),
                    other => after.objects.iter().find(|(_,target,_)| target == other).map(|(_,_,r)| r),
                };
                if !actual.is_some_and(|r| (r.direct ^ check.expected) & check.changed == 0) {
                    return Err(Failure::new("permission", "PostgreSQL did not apply every direct grant or revocation. Permission changes were rolled back. Check the grantor and object owner."));
                }
            }
        }
        tx.commit().await.map_err(sql_error)
    }.await;
    result.map_err(|mut error| {
        if plan.standalone && !plan.remove {
            error.message = format!(
                "Database created, but permission changes failed. Reopen it to retry. {}",
                error.message
            );
            error.code = "partial";
        }
        error
    })
}
