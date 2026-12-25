use super::{Failure, Result};
use std::collections::BTreeMap;

pub const FLAGS: [&str; 3] = ["LOGIN", "CREATEDB", "CREATEROLE"];
pub const DATABASE_RIGHTS: [&str; 3] = ["CONNECT", "CREATE", "TEMPORARY"];
pub const SCHEMA_RIGHTS: [&str; 2] = ["USAGE", "CREATE"];
pub const TABLE_RIGHTS: [&str; 4] = ["SELECT", "INSERT", "UPDATE", "DELETE"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgRole {
    pub oid: i64,
    pub name: String,
    pub flags: [bool; 3],
    pub superuser: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgDatabase {
    pub oid: i64,
    pub name: String,
    pub owner: String,
    pub limit: i32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Rights {
    pub direct: u8,
    pub effective: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PgTarget {
    Database(String),
    Schema(String),
    Table(String, String),
}

impl PgTarget {
    pub fn privileges(&self) -> &'static [&'static str] {
        match self {
            Self::Database(_) => &DATABASE_RIGHTS,
            Self::Schema(_) => &SCHEMA_RIGHTS,
            Self::Table(..) => &TABLE_RIGHTS,
        }
    }

    fn sql(&self) -> String {
        match self {
            Self::Database(db) => format!("DATABASE {}", ident(db)),
            Self::Schema(schema) => format!("SCHEMA {}", ident(schema)),
            Self::Table(schema, table) => format!("TABLE {}.{}", ident(schema), ident(table)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PgCatalog {
    pub current_db: String,
    pub current_user: String,
    pub object_role_oid: Option<i64>,
    pub databases: Vec<PgDatabase>,
    pub roles: Vec<PgRole>,
    // Empty role names represent PUBLIC, never a quoted role called "public".
    pub access: BTreeMap<(String, String), Rights>,
    pub objects: Vec<(i64, PgTarget, Rights)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PgEditor {
    Database(Option<String>),
    User(Option<String>),
    Objects { db: String, role: String },
}

impl PgEditor {
    pub fn original(&self) -> Option<&str> {
        match self {
            Self::Database(name) | Self::User(name) => name.as_deref(),
            Self::Objects { .. } => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AccessRow {
    pub target: PgTarget,
    pub role: String,
    pub rights: Rights,
    pub selected: u8,
    pub owner: bool,
    pub original_owner: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PgDraft {
    pub editor: PgEditor,
    pub name: String,
    pub limit: String,
    pub flags: [bool; 3],
    pub rows: Vec<AccessRow>,
}

fn invalid(message: &str) -> Failure {
    Failure::new("validation", message)
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl PgCatalog {
    pub fn draft(&self, editor: PgEditor) -> Result<PgDraft> {
        let name = editor.original().unwrap_or_default().to_owned();
        let mut flags = [true, false, false];
        let mut limit = "-1".to_string();
        let mut rows = Vec::new();
        let mut add = |target, role: String, rights: Rights, owner: String| {
            rows.push(AccessRow {
                target,
                owner: !role.is_empty() && role == owner,
                role,
                rights,
                selected: rights.direct,
                original_owner: owner,
            });
        };
        match &editor {
            PgEditor::Database(original) => {
                let owner = if original.is_some() {
                    let db = self
                        .databases
                        .iter()
                        .find(|db| db.name == name)
                        .ok_or_else(|| invalid("Database no longer available."))?;
                    limit = db.limit.to_string();
                    &db.owner
                } else {
                    &self.current_user
                };
                for role in std::iter::once("").chain(self.roles.iter().map(|r| r.name.as_str())) {
                    let rights = if original.is_none() && role.is_empty() {
                        Rights {
                            direct: 5,
                            effective: 5,
                        }
                    } else {
                        self.access
                            .get(&(name.clone(), role.to_owned()))
                            .copied()
                            .unwrap_or_default()
                    };
                    add(
                        PgTarget::Database(name.clone()),
                        role.to_owned(),
                        rights,
                        owner.clone(),
                    );
                }
            }
            PgEditor::User(original) => {
                if original.is_some() {
                    flags = self
                        .roles
                        .iter()
                        .find(|r| r.name == name)
                        .ok_or_else(|| invalid("User no longer available."))?
                        .flags;
                }
                for db in &self.databases {
                    let rights = if original.is_some() {
                        self.access
                            .get(&(db.name.clone(), name.clone()))
                            .copied()
                            .unwrap_or_default()
                    } else {
                        Rights {
                            direct: 0,
                            effective: self
                                .access
                                .get(&(db.name.clone(), String::new()))
                                .map_or(0, |r| r.direct),
                        }
                    };
                    add(
                        PgTarget::Database(db.name.clone()),
                        name.clone(),
                        rights,
                        db.owner.clone(),
                    );
                }
            }
            PgEditor::Objects { role, .. } => {
                for (_, target, rights) in &self.objects {
                    add(target.clone(), role.clone(), *rights, String::new());
                }
            }
        }
        Ok(PgDraft {
            editor,
            name,
            limit,
            flags,
            rows,
        })
    }
}

// Passwords never enter the review text or query history.
pub struct PgPlan {
    pub statements: Vec<String>,
    pub password_for: Option<String>,
    pub standalone: bool,
    pub remove: bool,
    pub checks: Vec<GrantCheck>,
    pub after: PgEditor,
}

pub struct GrantCheck {
    pub target: PgTarget,
    pub role: String,
    pub changed: u8,
    pub expected: u8,
}

impl PgPlan {
    pub fn preview(&self) -> String {
        let mut lines: Vec<_> = self.statements.iter().map(|s| format!("{s};")).collect();
        if let Some(role) = &self.password_for {
            lines.push(format!("ALTER ROLE {} PASSWORD '••••••••';", ident(role)));
        }
        lines.join("\n")
    }

    pub fn password_sql(&self, password: &str) -> Option<String> {
        self.password_for.as_ref().map(|role| {
            let escaped = password.replace('\\', "\\\\").replace('\'', "''");
            format!("ALTER ROLE {} PASSWORD E'{escaped}'", ident(role))
        })
    }
}

impl PgDraft {
    pub fn plan(&self, catalog: &PgCatalog, password: &str, remove: bool) -> Result<PgPlan> {
        let mut plan = PgPlan {
            statements: vec![],
            password_for: None,
            standalone: false,
            checks: vec![],
            after: match &self.editor {
                PgEditor::Database(_) => PgEditor::Database(Some(self.name.clone())),
                PgEditor::User(_) => PgEditor::User(Some(self.name.clone())),
                editor => editor.clone(),
            },
            remove,
        };
        let original = self.editor.original();
        let database = matches!(self.editor, PgEditor::Database(_));
        let user = matches!(self.editor, PgEditor::User(_));
        let kind = if database { "DATABASE" } else { "ROLE" };
        if let Some(old) = original {
            if (remove || old != self.name) && database && old == catalog.current_db {
                return Err(invalid(
                    "Connect through a different database to rename or drop the current one.",
                ));
            }
            if (remove || old != self.name) && user && old == catalog.current_user {
                return Err(invalid("You cannot rename or drop the connected user."));
            }
        }
        if remove {
            let old = original.ok_or_else(|| invalid("Select an existing database or user."))?;
            plan.standalone = database;
            plan.statements.push(format!("DROP {kind} {}", ident(old)));
            return Ok(plan);
        }
        if (database || user)
            && (self.name.trim().is_empty() || self.name.len() > 63 || self.name.contains('\0'))
        {
            return Err(invalid("Enter a name between 1 and 63 bytes."));
        }
        let name = ident(&self.name);
        if let Some(old) = original.filter(|old| *old != self.name) {
            plan.statements
                .push(format!("ALTER {kind} {} RENAME TO {name}", ident(old)));
        }
        let mut owners = vec![];
        if database {
            let limit = self
                .limit
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|n| *n >= -1)
                .ok_or_else(|| {
                    invalid("Use -1 for unlimited connections or a nonnegative integer.")
                })?;
            let owner = self
                .rows
                .iter()
                .find(|row| row.owner && !row.role.is_empty())
                .ok_or_else(|| invalid("Select a database owner."))?;
            if let Some(old) = original {
                let db = catalog
                    .databases
                    .iter()
                    .find(|db| db.name == old)
                    .ok_or_else(|| invalid("Database missing."))?;
                if limit != db.limit {
                    plan.statements
                        .push(format!("ALTER DATABASE {name} CONNECTION LIMIT {limit}"));
                }
                if db.owner != owner.role {
                    owners.push(format!(
                        "ALTER DATABASE {name} OWNER TO {}",
                        ident(&owner.role)
                    ));
                }
            } else {
                plan.standalone = true;
                plan.statements.push(format!(
                    "CREATE DATABASE {name} OWNER {} CONNECTION LIMIT {limit}",
                    ident(&owner.role)
                ));
            }
        } else if user {
            if password.contains('\0') {
                return Err(invalid("The password contains an invalid character."));
            }
            if !password.is_empty() {
                plan.password_for = Some(self.name.clone());
            }
            let old = catalog
                .roles
                .iter()
                .find(|r| Some(r.name.as_str()) == original);
            let mut options = vec![];
            for (i, flag) in FLAGS.iter().enumerate() {
                if old.map(|r| r.flags[i]) != Some(self.flags[i])
                    && (old.is_some() || self.flags[i])
                {
                    options.push(format!("{}{flag}", if self.flags[i] { "" } else { "NO" }));
                }
            }
            if original.is_none() {
                plan.statements.push(
                    format!("CREATE ROLE {name} {}", options.join(" "))
                        .trim_end()
                        .to_owned(),
                );
            } else if !options.is_empty() {
                plan.statements
                    .push(format!("ALTER ROLE {name} {}", options.join(" ")));
            }
        }
        for row in &self.rows {
            let role = if user {
                name.clone()
            } else if row.role.is_empty() {
                "PUBLIC".into()
            } else {
                ident(&row.role)
            };
            let target = if database {
                format!("DATABASE {name}")
            } else {
                row.target.sql()
            };
            let changed = row.selected ^ row.rights.direct;
            if changed != 0 {
                plan.checks.push(GrantCheck {
                    target: if database {
                        PgTarget::Database(self.name.clone())
                    } else {
                        row.target.clone()
                    },
                    role: if user {
                        self.name.clone()
                    } else {
                        row.role.clone()
                    },
                    changed,
                    expected: row.selected,
                });
            }
            for (i, privilege) in row.target.privileges().iter().enumerate() {
                let bit = 1 << i;
                if changed & bit == 0 {
                    continue;
                }
                plan.statements.push(if row.selected & bit != 0 {
                    format!("GRANT {privilege} ON {target} TO {role}")
                } else {
                    format!("REVOKE {privilege} ON {target} FROM {role}")
                });
            }
            if user && row.owner && (original.is_none() || row.original_owner != row.role) {
                owners.push(format!("ALTER {target} OWNER TO {name}"));
            }
        }
        plan.statements.extend(owners);
        if plan.statements.is_empty() && plan.password_for.is_none() {
            return Err(invalid("No changes to review."));
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> PgCatalog {
        PgCatalog {
            current_db: "postgres".into(),
            current_user: "admin".into(),
            roles: ["admin", "reader"]
                .into_iter()
                .enumerate()
                .map(|(i, name)| PgRole {
                    oid: i as i64 + 1,
                    name: name.into(),
                    flags: [true, false, false],
                    superuser: false,
                })
                .collect(),
            databases: vec![PgDatabase {
                oid: 3,
                name: "app".into(),
                owner: "admin".into(),
                limit: -1,
            }],
            access: [(
                ("app".into(), "reader".into()),
                Rights {
                    direct: 0,
                    effective: 5,
                },
            )]
            .into(),
            ..Default::default()
        }
    }

    #[test]
    fn both_editors_produce_the_same_grants_and_transfer() {
        let c = catalog();
        for editor in [
            PgEditor::Database(Some("app".into())),
            PgEditor::User(Some("reader".into())),
        ] {
            let mut d = c.draft(editor).unwrap();
            assert!(d.plan(&c, "", false).is_err());
            for row in &mut d.rows {
                row.owner = row.role == "reader";
                if row.owner {
                    row.selected = 2;
                }
            }
            assert_eq!(
                d.plan(&c, "", false).unwrap().preview(),
                "GRANT CREATE ON DATABASE \"app\" TO \"reader\";\nALTER DATABASE \"app\" OWNER TO \"reader\";"
            );
        }
    }

    #[test]
    fn password_is_excluded_from_review_and_identifiers_are_quoted() {
        let c = catalog();
        let mut d = c.draft(PgEditor::User(None)).unwrap();
        d.name = "a\"b".into();
        let secret = "not-in-review'\\";
        let plan = d.plan(&c, secret, false).unwrap();
        assert_eq!(
            plan.preview(),
            "CREATE ROLE \"a\"\"b\" LOGIN;\nALTER ROLE \"a\"\"b\" PASSWORD '••••••••';"
        );
        assert!(!plan.preview().contains(secret));
        d.name = "a".repeat(64);
        assert!(d.plan(&c, secret, false).is_err());
    }

    #[test]
    fn drop_targets_original_name_and_protects_active_connection() {
        let mut c = catalog();
        let mut d = c.draft(PgEditor::Database(Some("app".into()))).unwrap();
        d.name = "other".into();
        assert_eq!(
            d.plan(&c, "", true).unwrap().preview(),
            "DROP DATABASE \"app\";"
        );
        let mut role = c.draft(PgEditor::User(Some("reader".into()))).unwrap();
        role.name = "renamed".into();
        assert_eq!(
            role.plan(&c, "ignored", true).unwrap().preview(),
            r#"DROP ROLE "reader";"#
        );
        c.current_db = "app".into();
        assert!(d.plan(&c, "", true).is_err());
        assert!(d.plan(&c, "", false).is_err());
        let d = c.draft(PgEditor::User(Some("admin".into()))).unwrap();
        assert!(d.plan(&c, "", true).is_err());
    }
}
