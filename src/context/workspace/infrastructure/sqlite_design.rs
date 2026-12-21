use sqlx::{Connection, Row, SqliteConnection, SqlitePool};

use super::{
    super::domain::*,
    schema_sql::*,
    sql::{quote, table_name},
    sqlite::sqlite_error,
};

const ENGINE: Engine = Engine::Sqlite;

struct SqliteDesign {
    design: Design,
    ddl: String,
    dependents: Vec<String>,
    writable: Vec<String>,
    rowid: Option<String>,
}

fn table_constraint(part: &str) -> Result<Option<(String, &str)>> {
    let fields = tokens(part, ENGINE)?;
    let Some(first) = fields.first() else {
        return Ok(None);
    };
    if first.is("CONSTRAINT") && fields.len() >= 3 {
        return Ok(Some((fields[1].identifier(), &part[fields[2].start..])));
    }
    Ok((constraint_kind(part) != "Constraint").then_some((String::new(), part)))
}

fn column_constraints(part: &str) -> Result<Vec<(usize, usize, String, &str)>> {
    let fields = tokens(part, ENGINE)?;
    let mut clauses = Vec::new();
    let mut i = 1;
    while i < fields.len() {
        let field = &fields[i];
        if field.depth != 0 {
            i += 1;
            continue;
        }
        let name = if field.is("CONSTRAINT") && i + 2 < fields.len() {
            i += 2;
            fields[i - 1].identifier()
        } else {
            String::new()
        };
        let keyword = &fields[i];
        let kind = constraint_kind(keyword.text);
        let boundary = matches!(kind, "Primary key" | "Foreign key" | "Unique" | "Check")
            || ["NOT", "DEFAULT", "COLLATE", "GENERATED", "AS"]
                .iter()
                .any(|key| keyword.is(key));
        if boundary {
            // SET DEFAULT/NULL and NOT DEFERRABLE are part of REFERENCES.
            let previous = i.checked_sub(1).map(|p| &fields[p]);
            if previous.is_some_and(|p| p.is("SET"))
                || keyword.is("NOT") && fields.get(i + 1).is_some_and(|next| next.is("DEFERRABLE"))
            {
                i += 1;
                continue;
            }
            clauses.push((field.start, keyword.start, name, kind));
        }
        i += 1;
    }
    Ok(clauses
        .iter()
        .enumerate()
        .filter_map(|(i, (start, body, name, kind))| {
            let end = clauses.get(i + 1).map_or(part.len(), |next| next.0);
            (*kind != "Constraint").then(|| (*start, end, name.clone(), part[*body..end].trim()))
        })
        .collect())
}

fn sqlite_constraint(
    id: String,
    name: String,
    definition: &str,
    owner: Option<String>,
) -> DesignItem {
    DesignItem {
        id,
        name,
        kind: constraint_kind(definition).into(),
        definition: definition.into(),
        editable: true,
        owner,
    }
}

async fn read(connection: &mut SqliteConnection, object: &Object) -> Result<SqliteDesign> {
    if object.namespace != "main" {
        return Err(invalid("Only the main SQLite database is available."));
    }
    let table = sqlx::query(
        "SELECT s.sql, p.type, p.wr FROM main.sqlite_schema s JOIN pragma_table_list(?1) p
        ON p.schema='main' AND p.name=s.name WHERE s.name=?1 AND s.type IN ('table','view')",
    )
    .bind(&object.name)
    .fetch_optional(&mut *connection)
    .await
    .map_err(sqlite_error)?
    .ok_or_else(|| Failure::new("notFound", "The table or view no longer exists."))?;
    let ddl: String = table.try_get("sql").map_err(sqlite_error)?;
    let ordinary = table.get::<String, _>("type") == "table" && !object.name.starts_with("sqlite_");
    let metadata = sqlx::query(r#"SELECT name, type, "notnull" = 0 AND NOT (
        pk > 0 AND upper(type) = 'INTEGER' AND NOT EXISTS (
            SELECT 1 FROM pragma_index_list(?1, 'main') WHERE origin = 'pk'
        )), pk > 0, dflt_value, hidden FROM pragma_table_xinfo(?1, 'main') WHERE hidden <> 1 ORDER BY cid"#)
        .bind(&object.name).fetch_all(&mut *connection).await.map_err(sqlite_error)?;
    let mut columns = metadata
        .iter()
        .map(|row| DesignColumn {
            column: Column {
                name: row.get(0),
                data_type: row.get(1),
                nullable: row.get(2),
                primary: row.get(3),
                description: None,
            },
            default_sql: row.get(4),
            definition: None,
            extra: matches!(row.get::<i32, _>(5), 2 | 3).then(|| "Generated".into()),
        })
        .collect::<Vec<_>>();
    let writable = metadata
        .iter()
        .filter(|row| row.get::<i32, _>(5) == 0)
        .map(|row| row.get(0))
        .collect();
    let rowid = (ordinary && table.get::<i32, _>("wr") == 0)
        .then(|| {
            ["rowid", "_rowid_", "oid"]
                .into_iter()
                .find(|alias| {
                    !columns
                        .iter()
                        .any(|column| column.column.name.eq_ignore_ascii_case(alias))
                })
                .map(str::to_owned)
        })
        .flatten();

    let mut constraints = Vec::new();
    if ordinary {
        let (parts, _) = table_parts(&ddl, ENGINE)?;
        for (i, part) in parts.iter().enumerate() {
            if let Some((name, body)) = table_constraint(part)? {
                constraints.push(sqlite_constraint(i.to_string(), name, body, None));
            } else if let Some(first) = tokens(part, ENGINE)?.first() {
                let name = first.identifier();
                if let Some(column) = columns
                    .iter_mut()
                    .find(|column| column.column.name.eq_ignore_ascii_case(&name))
                {
                    column.definition = Some(part[first.end..].trim().into());
                    for (n, (_, _, name, body)) in column_constraints(part)?.into_iter().enumerate()
                    {
                        constraints.push(sqlite_constraint(
                            format!("{i}:{n}"),
                            name,
                            body,
                            Some(column.column.name.clone()),
                        ));
                    }
                }
            }
        }
    }

    let rows = sqlx::query(
        "SELECT i.name, i.[unique], i.origin, s.sql, (SELECT group_concat(name, ', ') FROM pragma_index_info(i.name, 'main'))
         FROM pragma_index_list(?1, 'main') i LEFT JOIN main.sqlite_schema s ON s.name=i.name ORDER BY i.name",
    ).bind(&object.name).fetch_all(&mut *connection).await.map_err(sqlite_error)?;
    let mut indexes = Vec::new();
    for row in rows {
        let name: String = row.get(0);
        let unique: bool = row.get(1);
        let origin: String = row.get(2);
        let sql: Option<String> = row.get(3);
        let definition = match &sql {
            Some(sql) => index_parts(sql, ENGINE)?.1.into(),
            None => format!("({})", row.get::<Option<String>, _>(4).unwrap_or_default()),
        };
        indexes.push(DesignItem {
            id: name.clone(),
            name,
            kind: if origin == "pk" {
                "Primary key"
            } else if unique {
                "Unique"
            } else {
                "Index"
            }
            .into(),
            definition,
            editable: ordinary && sql.is_some(),
            owner: None,
        });
    }
    let dependents = sqlx::query_scalar(
        "SELECT sql FROM main.sqlite_schema WHERE tbl_name=? AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY type, name",
    ).bind(&object.name).fetch_all(connection).await.map_err(sqlite_error)?;
    Ok(SqliteDesign {
        design: Design {
            columns,
            indexes,
            index_error: None,
            constraints,
            description: None,
            editable: ordinary,
            revision: String::new(),
        },
        ddl,
        dependents,
        writable,
        rowid,
    })
}

fn sqlite_index_change(
    object: &Object,
    design: &Design,
    change: &SchemaChange,
) -> Result<Vec<String>> {
    let old = original(&design.indexes, change, |item| &item.id)?;
    if old.is_some_and(|item| !item.editable) {
        return Err(invalid("Change the constraint that owns this index."));
    }
    let mut sql = Vec::new();
    if let Some(item) = old {
        sql.push(format!("DROP INDEX \"main\".{}", quote(ENGINE, &item.name)));
    }
    if !change.drop {
        let name = quote(ENGINE, change_name(change, false)?);
        let table = quote(ENGINE, &object.name);
        let suffix = fragment(&change.definition, ENGINE, false)?;
        let unique = if change.kind == "Unique" {
            "UNIQUE "
        } else {
            ""
        };
        sql.push(format!(
            "CREATE {unique}INDEX \"main\".{name} ON {table} {suffix}"
        ));
    }
    Ok(sql)
}

async fn rebuild(
    object: &Object,
    metadata: &SqliteDesign,
    parts: &[String],
    suffix: &str,
    old: Option<&DesignColumn>,
    rename: Option<String>,
) -> Result<Vec<String>> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    object.name.hash(&mut hash);
    let temporary = format!("__rowlark_design_{:016x}", hash.finish());
    let table = table_name(ENGINE, object);
    let temp_table = format!("\"main\".{}", quote(ENGINE, &temporary));
    let name = quote(ENGINE, &object.name);
    let table_sql = parts.join(",\n  ");
    let create = format!("CREATE TABLE {temp_table} (\n  {table_sql}\n) {suffix}")
        .trim_end()
        .to_owned();

    // Let SQLite resolve generated columns and INTEGER PRIMARY KEY aliases. CREATE TABLE
    // in memory validates the definition without locking or touching the user's file.
    let mut scratch = SqliteConnection::connect("sqlite::memory:")
        .await
        .map_err(sqlite_error)?;
    sqlx::query(&create)
        .execute(&mut scratch)
        .await
        .map_err(sqlite_error)?;
    let fields = sqlx::query(
        "SELECT name, hidden, pk > 0 AND upper(type) = 'INTEGER' AND NOT EXISTS (
            SELECT 1 FROM pragma_index_list(?1) WHERE origin='pk'
        ) AS rowid_alias FROM pragma_table_xinfo(?1) ORDER BY cid",
    )
    .bind(&temporary)
    .fetch_all(&mut scratch)
    .await
    .map_err(sqlite_error)?;
    let without_rowid: bool =
        sqlx::query_scalar("SELECT wr FROM pragma_table_list(?1) WHERE schema='main'")
            .bind(&temporary)
            .fetch_one(&mut scratch)
            .await
            .map_err(sqlite_error)?;
    let mut target = Vec::new();
    let mut source = Vec::new();
    let mut explicit_rowid = false;
    for field in &fields {
        let field_name: String = field.get(0);
        let generated = field.get::<i32, _>(1) != 0;
        if generated
            && old.is_some_and(|column| column.column.name == field_name)
            && metadata.writable.contains(&field_name)
        {
            return Err(invalid("Converting a stored column to a generated column would discard data. Add a generated column separately."));
        }
        if !generated
            && metadata
                .design
                .columns
                .iter()
                .any(|column| column.column.name == field_name)
        {
            explicit_rowid |= field.get::<bool, _>(2);
            target.push(quote(ENGINE, &field_name));
            source.push(quote(ENGINE, &field_name));
        }
    }
    if !without_rowid && !explicit_rowid {
        if let Some(old_alias) = &metadata.rowid {
            if let Some(new_alias) = ["rowid", "_rowid_", "oid"].into_iter().find(|alias| {
                !fields
                    .iter()
                    .any(|field| field.get::<String, _>(0).eq_ignore_ascii_case(alias))
            }) {
                target.insert(0, quote(ENGINE, new_alias));
                source.insert(0, quote(ENGINE, old_alias));
            }
        }
    }
    if target.is_empty() {
        return Err(invalid("This change leaves no writable columns to copy."));
    }
    let mut sql = vec![
        create,
        format!(
            "INSERT OR ABORT INTO {temp_table} ({}) SELECT {} FROM {table}",
            target.join(", "),
            source.join(", ")
        ),
    ];
    if tokens(&metadata.ddl, ENGINE)?
        .iter()
        .any(|t| t.is("AUTOINCREMENT"))
        && tokens(&table_sql, ENGINE)?
            .iter()
            .any(|t| t.is("AUTOINCREMENT"))
    {
        let before = literal(&object.name);
        let after = literal(&temporary);
        sql.push(format!("UPDATE main.sqlite_sequence SET seq = max(seq, coalesce((SELECT seq FROM main.sqlite_sequence WHERE name={before}), seq)) WHERE name={after}"));
        sql.push(format!("INSERT INTO main.sqlite_sequence (name, seq) SELECT {after}, seq FROM main.sqlite_sequence WHERE name={before} AND NOT EXISTS (SELECT 1 FROM main.sqlite_sequence WHERE name={after})"));
    }
    sql.extend([
        format!("DROP TABLE {table}"),
        "PRAGMA legacy_alter_table = ON".into(),
        format!("ALTER TABLE {temp_table} RENAME TO {name}"),
        "PRAGMA legacy_alter_table = OFF".into(),
    ]);
    sql.extend(metadata.dependents.iter().cloned());
    sql.extend(rename);
    Ok(sql)
}

async fn plan(
    object: &Object,
    metadata: &SqliteDesign,
    change: &SchemaChange,
) -> Result<SchemaPreview> {
    let design = &metadata.design;
    ensure_editable(design, change)?;
    if change.section == SchemaSection::Indexes {
        return design.preview(sqlite_index_change(object, design, change)?);
    }
    let (parts, suffix) = table_parts(&metadata.ddl, ENGINE)?;
    let mut definitions: Vec<String> = parts.iter().map(|part| (*part).into()).collect();
    let table = table_name(ENGINE, object);
    let mut rename = None;
    let old = match change.section {
        SchemaSection::Columns => {
            let old = original(&design.columns, change, |column| &column.column.name)?;
            if change.drop {
                let name = quote(ENGINE, &old.expect("validated original").column.name);
                return design.preview(vec![format!("ALTER TABLE {table} DROP COLUMN {name}")]);
            }
            let name = change_name(change, false)?;
            let definition = if change.definition.trim().is_empty() {
                ""
            } else {
                fragment(&change.definition, ENGINE, false)?
            };
            if let Some(old) = old {
                if old.column.name != name {
                    rename = Some(format!(
                        "ALTER TABLE {table} RENAME COLUMN {} TO {}",
                        quote(ENGINE, &old.column.name),
                        quote(ENGINE, name)
                    ));
                }
                if old.definition.as_deref() == Some(definition) {
                    return design.preview(rename.into_iter().collect());
                }
                let index = parts
                    .iter()
                    .position(|part| {
                        tokens(part, ENGINE).is_ok_and(|fields| {
                            fields.first().is_some_and(|first| {
                                first.identifier().eq_ignore_ascii_case(&old.column.name)
                            })
                        })
                    })
                    .ok_or_else(|| {
                        invalid("The selected column could not be found in the table definition.")
                    })?;
                definitions[index] = format!("{} {definition}", quote(ENGINE, &old.column.name));
            } else {
                let first_constraint = parts
                    .iter()
                    .position(|part| table_constraint(part).is_ok_and(|item| item.is_some()))
                    .unwrap_or(parts.len());
                definitions.insert(
                    first_constraint,
                    format!("{} {definition}", quote(ENGINE, name)),
                );
            }
            old
        }
        SchemaSection::Constraints => {
            let old = original(&design.constraints, change, |item| &item.id)?;
            let new = if change.drop {
                String::new()
            } else {
                constraint_sql(change_name(change, true)?, &change.definition, ENGINE)?
            };
            match old {
                Some(item) => {
                    let (part, inline) = item
                        .id
                        .split_once(':')
                        .map_or((item.id.as_str(), None), |(part, inline)| {
                            (part, Some(inline))
                        });
                    let i: usize = part.parse().expect("constraint part");
                    if let Some(inline) = inline {
                        let n: usize = inline.parse().expect("inline constraint");
                        let (start, end, _, _) = &column_constraints(parts[i])?[n];
                        definitions[i] = format!(
                            "{} {} {}",
                            parts[i][..*start].trim_end(),
                            new,
                            parts[i][*end..].trim_start()
                        )
                        .trim()
                        .into();
                    } else if change.drop {
                        definitions.remove(i);
                    } else {
                        definitions[i] = new;
                    }
                }
                None => definitions.push(new),
            }
            None
        }
        SchemaSection::Indexes => unreachable!(),
    };
    let sql = rebuild(object, metadata, &definitions, suffix, old, rename).await?;
    design.preview(sql)
}

pub(super) async fn design(pool: &SqlitePool, object: &Object) -> Result<Design> {
    Ok(
        read(&mut *pool.acquire().await.map_err(sqlite_error)?, object)
            .await?
            .design,
    )
}

pub(super) async fn preview(
    pool: &SqlitePool,
    object: &Object,
    change: &SchemaChange,
) -> Result<SchemaPreview> {
    plan(
        object,
        &read(&mut *pool.acquire().await.map_err(sqlite_error)?, object).await?,
        change,
    )
    .await
}

pub(super) async fn apply(
    pool: &SqlitePool,
    object: &Object,
    change: &SchemaChange,
    approved: &SchemaPreview,
) -> Result<()> {
    let mut connection = pool.acquire().await.map_err(sqlite_error)?;
    // This connection has temporary PRAGMA settings and must never return to the pool.
    connection.close_on_drop();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *connection)
        .await
        .map_err(sqlite_error)?;
    let mut tx = connection
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(sqlite_error)?;
    let preview = plan(object, &read(&mut tx, object).await?, change).await?;
    preview.check(approved)?;
    for statement in &preview.statements {
        sqlx::query(statement)
            .execute(&mut *tx)
            .await
            .map_err(sqlite_error)?;
    }
    if sqlx::query("PRAGMA main.foreign_key_check")
        .fetch_optional(&mut *tx)
        .await
        .map_err(sqlite_error)?
        .is_some()
    {
        return Err(invalid("This change would leave an invalid foreign key. Check existing rows and referenced keys."));
    }
    tx.commit().await.map_err(sqlite_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::workspace::domain::Connector;
    use crate::context::workspace::infrastructure::sqlite::Sqlite;

    #[tokio::test]
    async fn rebuild_preserves_rows_indexes_triggers_and_rejects_bad_constraints() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let db = Sqlite::connect(file.path().to_str().unwrap())
            .await
            .unwrap();
        db.query(
            "CREATE TABLE books (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT DEFAULT 'x,y', \
             slug TEXT GENERATED ALWAYS AS (lower(title)), CONSTRAINT title_check CHECK(length(title) > 0)); \
             CREATE INDEX title_index ON books (title) WHERE title IS NOT NULL; \
             CREATE TABLE log (title TEXT); \
             CREATE TRIGGER book_log AFTER INSERT ON books BEGIN INSERT INTO log VALUES (new.title); END; \
             CREATE VIEW reading AS SELECT title FROM books; \
             INSERT INTO books (id, title) VALUES (9, 'BOOK'), (99, 'deleted'); DELETE FROM books WHERE id = 99;",
            None,
            &Operation::default(),
        ).await.unwrap();
        let object = Object {
            namespace: "main".into(),
            name: "books".into(),
            kind: "table".into(),
            location: None,
        };
        let design = db.design(&object).await.unwrap();
        assert_eq!(design.columns[1].default_sql.as_deref(), Some("'x,y'"));
        assert_eq!(design.constraints.len(), 2);
        let mut change = SchemaChange {
            section: SchemaSection::Columns,
            original: Some("title".into()),
            name: "heading".into(),
            definition: "TEXT NOT NULL DEFAULT 'x,y'".into(),
            ..SchemaChange::default()
        };
        let preview = db.preview_schema(&object, &change).await.unwrap();
        db.apply_schema(&object, &change, &preview).await.unwrap();
        let design = db.design(&object).await.unwrap();
        assert!(!design.columns[1].column.nullable);
        assert!(design.indexes[0].definition.contains("heading"));
        assert!(db.apply_schema(&object, &change, &preview).await.is_err());
        change = SchemaChange {
            section: SchemaSection::Constraints,
            definition: "CHECK (id < 9)".into(),
            name: "bad".into(),
            ..SchemaChange::default()
        };
        let preview = db.preview_schema(&object, &change).await.unwrap();
        assert!(db.apply_schema(&object, &change, &preview).await.is_err());
        let result = db.query(
            "INSERT INTO books (heading) VALUES ('NEW'); \
             SELECT books.id, reading.heading, books.slug, (SELECT count(*) FROM log) FROM books JOIN reading USING (heading) ORDER BY books.id;",
            None, &Operation::default()
        ).await.unwrap();
        assert_eq!(result.rows[0][0], 9);
        assert_eq!(result.rows[1][0], 100);
        assert_eq!(result.rows[1][2], "new");
        assert_eq!(result.rows[1][3], 3);

        db.query("CREATE TABLE legacy (code TEXT PRIMARY KEY, label TEXT); INSERT INTO legacy (rowid, code) VALUES (42, 'x');",
            None, &Operation::default()).await.unwrap();
        let legacy = Object {
            name: "legacy".into(),
            ..object
        };
        let change = SchemaChange {
            section: SchemaSection::Columns,
            name: "rowid".into(),
            definition: "TEXT".into(),
            ..SchemaChange::default()
        };
        let preview = db.preview_schema(&legacy, &change).await.unwrap();
        db.apply_schema(&legacy, &change, &preview).await.unwrap();
        let result = db
            .query(
                "SELECT _rowid_, code, rowid FROM legacy",
                None,
                &Operation::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            result.rows,
            vec![vec![
                serde_json::json!(42),
                serde_json::json!("x"),
                serde_json::Value::Null
            ]]
        );
        db.query("UPDATE legacy SET label = 'duplicate'; INSERT INTO legacy (code, label) VALUES ('y', 'duplicate');",
            None, &Operation::default()).await.unwrap();
        let unique = SchemaChange {
            section: SchemaSection::Constraints,
            definition: "UNIQUE(label) ON CONFLICT IGNORE".into(),
            ..SchemaChange::default()
        };
        let preview = db.preview_schema(&legacy, &unique).await.unwrap();
        assert!(db.apply_schema(&legacy, &unique, &preview).await.is_err());
        assert_eq!(
            db.browse(&legacy, Browse::default())
                .await
                .unwrap()
                .rows
                .len(),
            2
        );
    }
}
