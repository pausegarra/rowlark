use serde_json::Value;

use super::{super::domain::*, schema_sql::*};

const ENGINE: Engine = Engine::Bigquery;

fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub(super) fn ident(value: &str) -> String {
    format!("`{}`", value.replace('\\', "\\\\").replace('`', "\\`"))
}

fn bq_string(value: &str) -> String {
    serde_json::to_string(value).expect("string serializes")
}

fn column_names(value: &Value) -> String {
    entries(value)
        .filter_map(Value::as_str)
        .map(ident)
        .collect::<Vec<_>>()
        .join(", ")
}

fn field_type(field: &Value) -> String {
    let base = match string(&field["type"]) {
        "INTEGER" => "INT64".into(),
        "FLOAT" => "FLOAT64".into(),
        "BOOLEAN" => "BOOL".into(),
        "RECORD" | "STRUCT" => format!(
            "STRUCT<{}>",
            entries(&field["fields"])
                .map(|nested| {
                    let required = if nested["mode"] == "REQUIRED" {
                        " NOT NULL"
                    } else {
                        ""
                    };
                    format!(
                        "{} {}{required}",
                        ident(string(&nested["name"])),
                        field_type(nested)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "RANGE" => format!("RANGE<{}>", string(&field["rangeElementType"]["type"])),
        "NUMERIC" | "BIGNUMERIC" if !field["precision"].is_null() => {
            let name = string(&field["type"]);
            let precision = string(&field["precision"]);
            if let Some(scale) = field["scale"].as_str() {
                format!("{name}({precision}, {scale})")
            } else {
                format!("{name}({precision})")
            }
        }
        "STRING" | "BYTES" if field["maxLength"].is_string() => format!(
            "{}({})",
            string(&field["type"]),
            string(&field["maxLength"])
        ),
        name => name.into(),
    };
    if field["mode"] == "REPEATED" {
        format!("ARRAY<{base}>")
    } else {
        base
    }
}

pub(super) fn metadata(table: &Value) -> Design {
    let editable = table["type"] == "TABLE" && table["cloneDefinition"].is_null();
    let keys = &table["tableConstraints"];
    let primary = &keys["primaryKey"]["columns"];
    let columns = entries(&table["schema"]["fields"])
        .map(|field| {
            let name = string(&field["name"]).to_owned();
            DesignColumn {
                column: Column {
                    primary: entries(primary).any(|field| field == &name),
                    name,
                    data_type: field_type(field),
                    nullable: field["mode"] != "REQUIRED",
                    description: field["description"].as_str().map(str::to_owned),
                },
                default_sql: field["defaultValueExpression"].as_str().map(str::to_owned),
                definition: None,
                extra: {
                    let mut options = Vec::new();
                    if let Some(value) = field["collation"].as_str() {
                        options.push(format!("COLLATE {}", bq_string(value)));
                    }
                    if table["timePartitioning"]["field"] == field["name"]
                        || table["rangePartitioning"]["field"] == field["name"]
                    {
                        options.push("Partitioning column".into());
                    }
                    if entries(&table["clustering"]["fields"])
                        .any(|column| column == &field["name"])
                    {
                        options.push("Clustering column".into());
                    }
                    (!options.is_empty()).then(|| options.join(" · "))
                },
            }
        })
        .collect();
    let mut constraints = Vec::new();
    if primary.is_array() {
        constraints.push(DesignItem {
            id: "pk".into(),
            name: String::new(),
            kind: "Primary key".into(),
            editable,
            definition: format!("PRIMARY KEY ({}) NOT ENFORCED", column_names(primary)),
            owner: None,
        });
    }
    for key in entries(&keys["foreignKeys"]) {
        let name = string(&key["name"]).to_owned();
        let target = &key["referencedTable"];
        let target = ident(&format!(
            "{}.{}.{}",
            string(&target["projectId"]),
            string(&target["datasetId"]),
            string(&target["tableId"])
        ));
        let pairs = &key["columnReferences"];
        let list = |field: &str| {
            entries(pairs)
                .map(|pair| ident(string(&pair[field])))
                .collect::<Vec<_>>()
                .join(", ")
        };
        constraints.push(DesignItem {
            id: format!("fk:{name}"),
            editable: editable && !name.is_empty(),
            name,
            kind: "Foreign key".into(),
            owner: None,
            definition: format!(
                "FOREIGN KEY ({}) REFERENCES {target} ({}) NOT ENFORCED",
                list("referencingColumn"),
                list("referencedColumn")
            ),
        });
    }
    constraints.sort_by(|first, second| first.id.cmp(&second.id));
    Design {
        columns,
        constraints,
        indexes: Vec::new(),
        index_error: None,
        editable,
        revision: String::new(),
        description: table["description"].as_str().map(str::to_owned),
    }
}

pub(super) fn indexes_sql(project: &str, object: &Object) -> String {
    let dataset = ident(&format!("{project}.{}", object.namespace));
    let name = bq_string(&object.name);
    format!("SELECT index_name, ddl, 'Search' AS kind FROM {dataset}.INFORMATION_SCHEMA.SEARCH_INDEXES WHERE table_name = {name}
        UNION ALL SELECT index_name, ddl, 'Vector' FROM {dataset}.INFORMATION_SCHEMA.VECTOR_INDEXES WHERE table_name = {name}
        ORDER BY kind, index_name")
}

pub(super) fn index_metadata(page: Page) -> Result<Vec<DesignItem>> {
    page.rows
        .into_iter()
        .map(|row| {
            let name = string(&row[0]).to_owned();
            let kind = string(&row[2]).to_owned();
            let (_, definition) = index_parts(string(&row[1]), ENGINE)?;
            Ok(DesignItem {
                id: format!("{kind}:{name}"),
                name,
                kind,
                definition: definition.trim_end_matches(';').trim_end().into(),
                editable: true,
                owner: None,
            })
        })
        .collect()
}

fn restricted_column(design: &Design, column: &DesignColumn) -> bool {
    column.column.primary
        || column.extra.as_ref().is_some_and(|extra| {
            extra.contains("Partitioning column") || extra.contains("Clustering column")
        })
        || design
            .constraints
            .iter()
            .filter(|item| item.kind == "Foreign key")
            .any(|item| {
                tokens(&item.definition, ENGINE).is_ok_and(|fields| {
                    fields
                        .iter()
                        .take_while(|field| !field.is("REFERENCES"))
                        .any(|field| field.depth == 1 && field.identifier() == column.column.name)
                })
            })
}

fn columns(table: &str, design: &Design, change: &SchemaChange) -> Result<Vec<String>> {
    let old = original(&design.columns, change, |column| &column.column.name)?;
    if old.is_some_and(|column| {
        (change.drop || column.column.name != change.name) && restricted_column(design, column)
    }) {
        return Err(invalid(
            "BigQuery cannot rename or delete a column used for a key, partitioning or clustering.",
        ));
    }
    if change.drop {
        return Ok(vec![format!(
            "ALTER TABLE {table} DROP COLUMN {}",
            ident(&old.expect("validated original").column.name)
        )]);
    }
    let name = change_name(change, false)?;
    let quoted = ident(name);
    let config = change
        .column
        .as_ref()
        .ok_or_else(|| invalid("Enter column settings."))?;
    let data_type = fragment(&config.data_type, ENGINE, true)?;
    let default = config.default_sql.trim();
    if !default.is_empty() {
        fragment(default, ENGINE, false)?;
    }
    let mut statements = Vec::new();
    if let Some(old) = old {
        let current = ident(&old.column.name);
        let prefix = format!("ALTER TABLE {table} ALTER COLUMN {current}");
        if !config.nullable && old.column.nullable {
            return Err(invalid(
                "BigQuery cannot make an existing column required with ALTER COLUMN.",
            ));
        }
        if old.column.data_type != data_type {
            statements.push(format!("{prefix} SET DATA TYPE {data_type}"));
        }
        if config.nullable && !old.column.nullable {
            statements.push(format!("{prefix} DROP NOT NULL"));
        }
        if default != old.default_sql.as_deref().unwrap_or("") {
            statements.push(if default.is_empty() {
                format!("{prefix} DROP DEFAULT")
            } else {
                format!("{prefix} SET DEFAULT {default}")
            });
        }
        if config.description != old.column.description.as_deref().unwrap_or("") {
            let description = if config.description.is_empty() {
                "NULL".into()
            } else {
                bq_string(&config.description)
            };
            statements.push(format!("{prefix} SET OPTIONS (description={description})"));
        }
        if name != old.column.name {
            statements.push(format!(
                "ALTER TABLE {table} RENAME COLUMN {current} TO {quoted}"
            ));
        }
    } else {
        if !config.nullable {
            return Err(invalid(
                "BigQuery requires new top-level columns to be nullable or repeated.",
            ));
        }
        let description = if config.description.is_empty() {
            String::new()
        } else {
            format!(" OPTIONS (description={})", bq_string(&config.description))
        };
        statements.push(format!(
            "ALTER TABLE {table} ADD COLUMN {quoted} {data_type}{description}"
        ));
        if !default.is_empty() {
            statements.push(format!(
                "ALTER TABLE {table} ALTER COLUMN {quoted} SET DEFAULT {default}"
            ));
        }
    }
    Ok(statements)
}

fn index_type(kind: &str) -> Result<&str> {
    match kind {
        "Vector" => Ok("VECTOR"),
        "Search" => Ok("SEARCH"),
        _ => Err(invalid("Select an index type.")),
    }
}

pub(super) fn plan(
    project: &str,
    object: &Object,
    design: &Design,
    change: &SchemaChange,
) -> Result<SchemaPreview> {
    ensure_editable(design, change)?;
    let table = ident(&format!("{project}.{}.{}", object.namespace, object.name));
    let mut sql = Vec::new();
    match change.section {
        SchemaSection::Columns => sql = columns(&table, design, change)?,
        SchemaSection::Indexes => {
            if let Some(error) = &design.index_error {
                return Err(invalid(error));
            }
            let old = original(&design.indexes, change, |item| &item.id)?;
            let index_column = |definition: &str| {
                tokens(definition, ENGINE).ok().and_then(|fields| {
                    fields
                        .iter()
                        .find(|field| field.depth == 1)
                        .map(|field| field.identifier())
                })
            };
            let replacing = old.is_some_and(|old| {
                !change.drop
                    && old.name == change.name
                    && old.kind == "Vector"
                    && change.kind == "Vector"
                    && index_column(&old.definition) == index_column(&change.definition)
            });
            if let Some(old) = old.filter(|_| !replacing) {
                sql.push(format!(
                    "DROP {} INDEX {} ON {table}",
                    index_type(&old.kind)?,
                    ident(&old.name)
                ));
            }
            if !change.drop {
                let name = ident(change_name(change, false)?);
                let kind = index_type(&change.kind)?;
                let definition = fragment(&change.definition, ENGINE, false)?;
                let replace = if replacing { " OR REPLACE" } else { "" };
                sql.push(format!(
                    "CREATE{replace} {kind} INDEX {name} ON {table} {definition}"
                ));
            }
        }
        SchemaSection::Constraints => {
            let old = original(&design.constraints, change, |item| &item.id)?;
            if let Some(old) = old {
                if !old.editable {
                    return Err(invalid("This key has no addressable name."));
                }
                let drop = if old.kind == "Primary key" {
                    "PRIMARY KEY".to_owned()
                } else {
                    format!("CONSTRAINT {}", ident(&old.name))
                };
                sql.push(format!("ALTER TABLE {table} DROP {drop}"));
            }
            if !change.drop {
                let definition = fragment(&change.definition, ENGINE, false)?;
                let name = match constraint_kind(definition) {
                    "Primary key" => String::new(),
                    "Foreign key" => format!("CONSTRAINT {} ", ident(change_name(change, false)?)),
                    _ => return Err(invalid("BigQuery supports primary and foreign keys here.")),
                };
                let enforcement = if definition.to_ascii_uppercase().ends_with("NOT ENFORCED") {
                    ""
                } else {
                    " NOT ENFORCED"
                };
                sql.push(format!(
                    "ALTER TABLE {table} ADD {name}{definition}{enforcement}"
                ));
            }
        }
    }
    design.preview(sql)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn previews_changes_using_the_table_project_and_native_key_rules() {
        let object = Object {
            namespace: "retail".into(),
            name: "orders".into(),
            kind: "table".into(),
            location: Some("EU".into()),
        };
        let mut design = metadata(&json!({
            "type": "TABLE",
            "schema": {"fields": [
                {"name": "id", "type": "INTEGER", "mode": "REQUIRED"},
                {"name": "amount", "type": "NUMERIC", "precision": "12", "scale": "2", "defaultValueExpression": "0"}
            ]},
            "tableConstraints": {"primaryKey": {"columns": ["id"]}}
        }));
        assert_eq!(design.columns[1].column.data_type, "NUMERIC(12, 2)");
        assert_eq!(design.columns[1].default_sql.as_deref(), Some("0"));
        let key = SchemaChange {
            section: SchemaSection::Constraints,
            original: Some("pk".into()),
            name: "".into(),
            definition: "PRIMARY KEY (`amount`)".into(),
            ..SchemaChange::default()
        };
        let preview = plan("my-project", &object, &design, &key).unwrap();
        assert_eq!(
            preview.statements,
            [
                "ALTER TABLE `my-project.retail.orders` DROP PRIMARY KEY",
                "ALTER TABLE `my-project.retail.orders` ADD PRIMARY KEY (`amount`) NOT ENFORCED"
            ]
        );
        let drop = SchemaChange {
            section: SchemaSection::Columns,
            original: Some("id".into()),
            drop: true,
            ..SchemaChange::default()
        };
        assert!(plan("my-project", &object, &design, &drop).is_err());

        design.indexes.push(DesignItem {
            id: "Vector:embedding_ix".into(),
            name: "embedding_ix".into(),
            kind: "Vector".into(),
            definition: "(`embedding`) OPTIONS(index_type='IVF')".into(),
            editable: true,
            owner: None,
        });
        let mut index = SchemaChange {
            section: SchemaSection::Indexes,
            original: Some("Vector:embedding_ix".into()),
            name: "embedding_ix".into(),
            kind: "Vector".into(),
            definition: "(`embedding`) OPTIONS(index_type='TREE_AH')".into(),
            ..SchemaChange::default()
        };
        assert!(plan("my-project", &object, &design, &index)
            .unwrap()
            .statements[0]
            .starts_with("CREATE OR REPLACE VECTOR INDEX"));
        index.definition = "(`other_embedding`) OPTIONS(index_type='IVF')".into();
        let statements = plan("my-project", &object, &design, &index)
            .unwrap()
            .statements;
        assert!(statements[0].starts_with("DROP VECTOR INDEX"));
        assert!(statements[1].starts_with("CREATE VECTOR INDEX"));
    }
}
