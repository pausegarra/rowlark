use super::{super::domain::*, sql::quote};

pub(super) fn invalid(message: impl Into<String>) -> Failure {
    Failure::new("validation", message)
}

pub(super) fn ensure_editable(design: &Design, change: &SchemaChange) -> Result<()> {
    if change
        .revision
        .as_ref()
        .is_some_and(|revision| *revision != design.revision())
    {
        return Err(Failure::new(
            "changed",
            "The table definition changed. Close this editor and open the item again.",
        ));
    }
    if design.editable {
        Ok(())
    } else {
        Err(invalid("This object has a read-only structure."))
    }
}

pub(super) fn change_name(change: &SchemaChange, optional: bool) -> Result<&str> {
    let name = &change.name;
    if name.contains('\0') || (!optional && name.trim().is_empty()) {
        return Err(invalid("Enter a valid name."));
    }
    Ok(name)
}

pub(super) fn original<'a, T>(
    items: &'a [T],
    change: &SchemaChange,
    id: impl Fn(&T) -> &str,
) -> Result<Option<&'a T>> {
    match &change.original {
        Some(name) => items
            .iter()
            .find(|item| id(item) == name)
            .map(Some)
            .ok_or_else(|| {
                Failure::new("changed", "The selected item changed. Refresh Structure.")
            }),
        None if change.drop => Err(invalid("Select an item to delete.")),
        None => Ok(None),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Token<'a> {
    pub text: &'a str,
    pub start: usize,
    pub end: usize,
    pub depth: usize,
}

impl Token<'_> {
    pub fn is(&self, word: &str) -> bool {
        self.text.eq_ignore_ascii_case(word)
    }

    pub fn identifier(&self) -> String {
        match self.text.as_bytes().first() {
            Some(b'"' | b'`' | b'\'') => {
                let delimiter = &self.text[..1];
                self.text[1..self.text.len() - 1].replace(&delimiter.repeat(2), delimiter)
            }
            Some(b'[') => self.text[1..self.text.len() - 1].into(),
            _ => self.text.into(),
        }
    }
}

pub(super) fn tokens(sql: &str, engine: Engine) -> Result<Vec<Token<'_>>> {
    let bytes = sql.as_bytes();
    let mut result = Vec::new();
    let mut cursor = 0;
    let mut depth = 0_usize;
    let bad_sql = || invalid("SQL definition has unbalanced quotes or parentheses.");
    while cursor < bytes.len() {
        let start = cursor;
        let byte = bytes[cursor];
        cursor += 1;
        if byte.is_ascii_whitespace() {
            continue;
        }
        if sql[start..].starts_with("--") || (engine == Engine::Mysql && byte == b'#') {
            cursor = sql[start..]
                .find('\n')
                .map_or(bytes.len(), |end| start + end);
            continue;
        }
        if sql[start..].starts_with("/*") {
            cursor = sql[start + 2..]
                .find("*/")
                .map(|end| start + 4 + end)
                .ok_or_else(bad_sql)?;
            continue;
        }
        if byte == b')' || (byte == b']' && engine != Engine::Sqlite) {
            depth = depth.checked_sub(1).ok_or_else(bad_sql)?;
        }
        if matches!(byte, b'\'' | b'"' | b'`') || (byte == b'[' && engine == Engine::Sqlite) {
            let end = if byte == b'[' { b']' } else { byte };
            let escaped = matches!(engine, Engine::Mysql | Engine::Bigquery)
                || (engine == Engine::Postgres
                    && start > 0
                    && matches!(bytes[start - 1], b'e' | b'E'));
            loop {
                let next = *bytes.get(cursor).ok_or_else(bad_sql)?;
                cursor += 1;
                if escaped && next == b'\\' && (byte != b'`' || engine == Engine::Bigquery) {
                    cursor += 1;
                } else if next == end {
                    if byte != b'[' && bytes.get(cursor) == Some(&end) {
                        cursor += 1;
                    } else {
                        break;
                    }
                }
            }
        } else if byte == b'$' && engine == Engine::Postgres {
            if let Some(end) = sql[cursor..].find('$') {
                let tag = &sql[cursor..cursor + end];
                if tag
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    let tag = &sql[start..cursor + end + 1];
                    cursor += end + 1;
                    cursor += sql[cursor..].find(tag).ok_or_else(bad_sql)? + tag.len();
                }
            }
        } else if byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii() {
            while bytes.get(cursor).is_some_and(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || !byte.is_ascii()
            }) {
                cursor += 1;
            }
        }
        result.push(Token {
            text: &sql[start..cursor],
            start,
            end: cursor,
            depth,
        });
        if byte == b'(' || (byte == b'[' && engine != Engine::Sqlite) {
            depth += 1;
        }
    }
    if depth != 0 {
        return Err(bad_sql());
    }
    Ok(result)
}

pub(super) fn fragment(sql: &str, engine: Engine, allow_comma: bool) -> Result<&str> {
    let sql = sql.trim();
    let fields = tokens(sql, engine)?;
    if fields.is_empty()
        || fields
            .iter()
            .any(|token| token.is(";") || (!allow_comma && token.is(",") && token.depth == 0))
    {
        return Err(invalid("Enter one SQL definition or expression."));
    }
    // A trailing line comment would consume a closing delimiter or the next ALTER clause.
    if fields
        .last()
        .is_some_and(|token| sql[token.end..].trim_start().starts_with("--"))
    {
        return Err(invalid("Remove the trailing SQL line comment."));
    }
    Ok(sql)
}

pub(super) fn table_parts(ddl: &str, engine: Engine) -> Result<(Vec<&str>, &str)> {
    let tokens = tokens(ddl, engine)?;
    let start = tokens
        .iter()
        .find(|token| token.is("(") && token.depth == 0)
        .ok_or_else(|| invalid("The table definition could not be read."))?
        .end;
    let end = tokens
        .iter()
        .find(|token| token.is(")") && token.depth == 0 && token.start >= start)
        .ok_or_else(|| invalid("The table definition could not be read."))?
        .start;
    let mut parts = Vec::new();
    let mut cursor = start;
    for token in tokens
        .iter()
        .filter(|token| token.depth == 1 && token.is(",") && token.start < end)
    {
        parts.push(ddl[cursor..token.start].trim());
        cursor = token.end;
    }
    parts.push(ddl[cursor..end].trim());
    Ok((parts, ddl[end + 1..].trim()))
}

pub(super) fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub(super) fn constraint_kind(definition: &str) -> &str {
    let prefix = definition
        .split(|ch: char| ch.is_whitespace() || ch == '(')
        .next()
        .unwrap_or_default();
    if prefix.eq_ignore_ascii_case("PRIMARY") {
        "Primary key"
    } else if prefix.eq_ignore_ascii_case("FOREIGN") || prefix.eq_ignore_ascii_case("REFERENCES") {
        "Foreign key"
    } else if prefix.eq_ignore_ascii_case("UNIQUE") {
        "Unique"
    } else if prefix.eq_ignore_ascii_case("CHECK") {
        "Check"
    } else if prefix.eq_ignore_ascii_case("EXCLUDE") {
        "Exclusion"
    } else {
        "Constraint"
    }
}

pub(super) fn constraint_sql(name: &str, definition: &str, engine: Engine) -> Result<String> {
    let suffix = fragment(definition, engine, false)?;
    if constraint_kind(suffix) == "Constraint" {
        return Err(invalid(
            "Enter a primary key, foreign key, unique, check or exclusion definition.",
        ));
    }
    Ok(if name.is_empty() {
        suffix.into()
    } else {
        format!("CONSTRAINT {} {suffix}", quote(engine, name))
    })
}

pub(super) fn index_parts(sql: &str, engine: Engine) -> Result<(&str, &str)> {
    let fields = tokens(sql, engine)?;
    let on = fields
        .iter()
        .position(|token| token.is("ON"))
        .ok_or_else(|| invalid("The index definition could not be read."))?;
    let suffix = fields
        .iter()
        .skip(on + 2)
        .find(|token| token.is("USING") || token.is("("))
        .ok_or_else(|| invalid("The index definition could not be read."))?;
    let kind = if fields.iter().take(on).any(|token| token.is("UNIQUE")) {
        "Unique"
    } else {
        "Index"
    };
    Ok((kind, sql[suffix.start..].trim()))
}
