use super::{Column, Failure, Result};
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Design {
    pub columns: Vec<DesignColumn>,
    pub indexes: Vec<DesignItem>,
    pub index_error: Option<String>,
    pub constraints: Vec<DesignItem>,
    pub description: Option<String>,
    pub editable: bool,
    pub revision: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignColumn {
    #[serde(flatten)]
    pub column: Column,
    pub default_sql: Option<String>,
    pub definition: Option<String>,
    pub extra: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub definition: String,
    pub editable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SchemaSection {
    #[default]
    Columns,
    Indexes,
    Constraints,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaChange {
    pub section: SchemaSection,
    pub original: Option<String>,
    pub name: String,
    #[serde(default)]
    pub definition: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub drop: bool,
    pub column: Option<ColumnSettings>,
    pub revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnSettings {
    pub data_type: String,
    pub nullable: bool,
    pub default_sql: String,
    pub description: String,
    #[serde(default)]
    pub extra: String,
    #[serde(default)]
    pub using_sql: String,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaPreview {
    pub statements: Vec<String>,
    pub revision: String,
}

impl Design {
    pub fn revision(&self) -> String {
        let mut hash = DefaultHasher::new();
        serde_json::to_string(&(
            &self.columns,
            &self.indexes,
            &self.constraints,
            &self.description,
            self.editable,
            self.index_error.is_some(),
        ))
        .expect("design serializes")
        .hash(&mut hash);
        format!("{:016x}", hash.finish())
    }

    pub fn preview(&self, statements: Vec<String>) -> Result<SchemaPreview> {
        if statements.is_empty() {
            return Err(Failure::new(
                "validation",
                "Change a setting before reviewing the SQL.",
            ));
        }
        Ok(SchemaPreview {
            statements,
            revision: self.revision(),
        })
    }
}

impl SchemaPreview {
    pub fn check(&self, approved: &Self) -> Result<()> {
        if self == approved {
            Ok(())
        } else {
            Err(Failure::new(
                "changed",
                "The table definition changed. Refresh Structure and review the SQL again.",
            ))
        }
    }
}
