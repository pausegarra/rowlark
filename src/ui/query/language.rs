use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use sql_dialect_fmt_formatter::{
    FormatOptions, KeywordCase, SelectItemLayout, format_with_diagnostics,
};
use sql_dialect_fmt_lexer::{Dialect, SyntaxKind, tokenize_for_dialect};
use sql_dialect_fmt_syntax::{is_builtin_type, keyword_kind_for, keyword_texts};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SqlDialect {
    Postgres,
    Mysql,
    Sqlite,
    BigQuery,
}

impl SqlDialect {
    fn dialect(self) -> Dialect {
        match self {
            Self::Postgres => Dialect::PostgreSql,
            Self::Mysql => Dialect::MySql,
            Self::Sqlite => Dialect::Sqlite,
            Self::BigQuery => Dialect::BigQuery,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SqlCatalog {
    pub project: String,
    pub namespaces: Vec<String>,
    pub tables: HashMap<String, Vec<SqlTable>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlTable {
    pub name: String,
    pub kind: String,
    pub columns: Option<Vec<String>>,
}

pub(super) fn format_sql(text: &str, dialect: SqlDialect) -> Result<String, &'static str> {
    let options = FormatOptions::default()
        .with_dialect(dialect.dialect())
        .with_keyword_case(KeywordCase::Upper)
        .with_select_item_layout(SelectItemLayout::Vertical)
        .with_indent_width(2);
    let result = format_with_diagnostics(text, &options);
    if !result.parse_errors.is_empty() {
        return Err("Could not format this SQL statement.");
    }
    let mut formatted = result.formatted.trim_end().to_owned();
    // The Rust formatter supplies a final delimiter. Keep the existing editor's convention.
    if !text.trim_end().ends_with(';') && formatted.ends_with(';') {
        formatted.pop();
    }
    Ok(formatted)
}

#[derive(Clone, Debug)]
pub(super) struct Token {
    pub range: Range<usize>,
    pub kind: SyntaxKind,
    pub color: SyntaxColor,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum SyntaxColor {
    Text,
    Comment,
    String,
    Number,
    Keyword,
    Type,
    Operator,
}

pub(super) fn tokens(text: &str, dialect: SqlDialect) -> Vec<Token> {
    let native_dialect = dialect.dialect();
    let mut start = 0;
    tokenize_for_dialect(text, native_dialect)
        .tokens
        .into_iter()
        .map(|token| {
            let end = start + token.text.len();
            let color = match token.kind {
                SyntaxKind::COMMENT | SyntaxKind::BLOCK_COMMENT => SyntaxColor::Comment,
                SyntaxKind::STRING | SyntaxKind::DOLLAR_STRING => SyntaxColor::String,
                SyntaxKind::FLOAT_NUMBER | SyntaxKind::INT_NUMBER => SyntaxColor::Number,
                SyntaxKind::IDENT if is_builtin_type(token.text) => SyntaxColor::Type,
                SyntaxKind::IDENT if keyword_kind_for(token.text, native_dialect).is_some() => {
                    SyntaxColor::Keyword
                }
                SyntaxKind::EQ
                | SyntaxKind::NEQ
                | SyntaxKind::GT
                | SyntaxKind::GTE
                | SyntaxKind::LT
                | SyntaxKind::LTE
                | SyntaxKind::PLUS
                | SyntaxKind::MINUS
                | SyntaxKind::STAR
                | SyntaxKind::SLASH
                | SyntaxKind::PERCENT
                | SyntaxKind::CONCAT
                | SyntaxKind::COLON2
                | SyntaxKind::VARIABLE
                | SyntaxKind::PLACEHOLDER => SyntaxColor::Operator,
                _ => SyntaxColor::Text,
            };
            let item = Token {
                range: start..end,
                kind: token.kind,
                color,
            };
            start = end;
            item
        })
        .collect()
}

pub(super) fn statement(text: &str, tokens: &[Token], selection: Range<usize>) -> String {
    if !selection.is_empty() {
        return text[selection].trim().to_owned();
    }
    current_statement(tokens, selection.start)
        .map_or(text, |range| &text[range])
        .trim()
        .to_owned()
}

fn current_statement(tokens: &[Token], pos: usize) -> Option<Range<usize>> {
    let mut previous = None;
    let mut start = None;
    let mut end = 0;
    let mut depth = 0usize;
    for token in tokens.iter().filter(|token| !token.kind.is_trivia()) {
        if start.is_none() {
            if token.range.start > pos && previous.is_some() {
                break;
            }
            start = Some(token.range.start);
        }
        end = token.range.end;
        match token.kind {
            SyntaxKind::L_PAREN | SyntaxKind::L_BRACKET | SyntaxKind::L_BRACE => depth += 1,
            SyntaxKind::R_PAREN | SyntaxKind::R_BRACKET | SyntaxKind::R_BRACE => {
                depth = depth.saturating_sub(1)
            }
            SyntaxKind::SEMICOLON if depth == 0 => {
                previous = start.take().map(|start| start..end);
            }
            _ => {}
        }
    }
    start.map(|start| start..end).or(previous)
}

fn statement_tokens(tokens: &[Token], pos: usize) -> &[Token] {
    let Some(range) = current_statement(tokens, pos) else {
        return &[];
    };
    let start = tokens.partition_point(|token| token.range.end <= range.start);
    let end = tokens.partition_point(|token| token.range.start < range.end);
    &tokens[start..end]
}

#[derive(Clone, Debug)]
pub(super) struct Suggestion {
    pub name: String,
    pub detail: String,
    pub insert: String,
    pub replace: Range<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum LoadCatalog {
    Namespace(String),
    Columns { namespace: String, table: String },
}

#[derive(Default)]
pub(super) struct Completions {
    pub options: Vec<Suggestion>,
    pub load: Option<LoadCatalog>,
}

struct CompletionPath<'a> {
    parts: Vec<&'a str>,
    partial: &'a str,
    whole: Range<usize>,
    replace: Range<usize>,
    quote: Option<(char, bool)>,
}

fn path_at<'a>(
    text: &'a str,
    tokens: &[Token],
    pos: usize,
    dialect: SqlDialect,
) -> Option<CompletionPath<'a>> {
    let token_index = tokens.partition_point(|token| token.range.end < pos);
    let token = tokens
        .get(token_index)
        .filter(|token| token.range.start < pos);
    if token.is_some_and(|token| {
        token.kind.is_comment()
            || matches!(token.kind, SyntaxKind::STRING | SyntaxKind::DOLLAR_STRING)
    }) {
        return None;
    }
    if dialect != SqlDialect::BigQuery {
        return Some(identifier_path(text, tokens, pos, token_index));
    }
    let quote_open = token.filter(|token| {
        token.kind == SyntaxKind::QUOTED_IDENT
            && text.as_bytes()[token.range.start] == b'`'
            && (pos < token.range.end
                || pos == token.range.start + 1
                || text.as_bytes()[pos - 1] != b'`')
    });
    let name_char = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '-';
    let (start, end) = if let Some(token) = quote_open {
        let end = text[pos..token.range.end]
            .find(['.', '`'])
            .map_or(token.range.end, |end| pos + end);
        (token.range.start + 1, end)
    } else {
        let start = text[..pos]
            .char_indices()
            .rev()
            .find(|&(_, ch)| ch != '.' && !name_char(ch))
            .map_or(0, |(index, ch)| index + ch.len_utf8());
        let end = text[pos..]
            .find(|ch| !name_char(ch))
            .map_or(text.len(), |end| pos + end);
        (start, end)
    };
    let mut parts = text[start..pos].split('.').collect::<Vec<_>>();
    let partial = parts.pop().unwrap_or_default();
    Some(CompletionPath {
        parts,
        partial,
        whole: start..end,
        replace: pos - partial.len()..end,
        quote: quote_open.map(|_| ('`', false)),
    })
}

fn identifier_path<'a>(
    text: &'a str,
    tokens: &[Token],
    pos: usize,
    token_index: usize,
) -> CompletionPath<'a> {
    let current = tokens.get(token_index);
    let identifier =
        |token: &&Token| matches!(token.kind, SyntaxKind::IDENT | SyntaxKind::QUOTED_IDENT);
    let mut previous = token_index;
    let mut replace = pos..pos;
    let mut quote = None;
    if let Some(token) = current.filter(identifier) {
        replace = token.range.clone();
        if token.kind == SyntaxKind::QUOTED_IDENT {
            let opener = text.as_bytes()[replace.start] as char;
            let closer = if opener == '[' { ']' } else { opener };
            replace.start += 1;
            let closed =
                replace.end > replace.start && text.as_bytes()[replace.end - 1] == closer as u8;
            if closed {
                replace.end -= 1;
            }
            quote = Some((closer, !closed));
        }
    } else if current.is_some_and(|token| token.kind == SyntaxKind::DOT && token.range.end == pos) {
        previous += 1;
        if let Some(next) = tokens
            .get(previous)
            .filter(identifier)
            .filter(|token| token.range.start == pos)
        {
            return identifier_path(text, tokens, next.range.start, previous);
        }
    }
    let mut before = tokens[..previous.min(tokens.len())]
        .iter()
        .rev()
        .filter(|token| !token.kind.is_trivia());
    let mut parts = Vec::new();
    while before
        .next()
        .is_some_and(|token| token.kind == SyntaxKind::DOT)
    {
        let Some(token) = before.next().filter(identifier) else {
            break;
        };
        parts.push(identifier_name(text, token));
    }
    parts.reverse();
    CompletionPath {
        partial: &text[replace.start..pos.clamp(replace.start, replace.end)],
        whole: replace.clone(),
        parts,
        replace,
        quote,
    }
}

fn identifier_name<'a>(text: &'a str, token: &Token) -> &'a str {
    let raw = &text[token.range.clone()];
    if token.kind != SyntaxKind::QUOTED_IDENT {
        return raw;
    }
    let closer = if raw.starts_with('[') {
        ']'
    } else {
        raw.as_bytes()[0] as char
    };
    raw[1..].strip_suffix(closer).unwrap_or(&raw[1..])
}

pub(super) fn completions(
    text: &str,
    tokens: &[Token],
    pos: usize,
    explicit: bool,
    dialect: SqlDialect,
    catalog: &SqlCatalog,
) -> Completions {
    let Some(path) = path_at(text, tokens, pos, dialect) else {
        return Completions::default();
    };
    if !explicit && path.partial.is_empty() && path.parts.is_empty() && path.quote.is_none() {
        return Completions::default();
    }
    let mut result = Completions::default();
    let prefix = path.partial.to_lowercase();
    let mut seen = HashSet::new();
    let mut add = |name: &str, detail: &str, kind: SuggestionKind| {
        let lowered = name.to_lowercase();
        if name.is_empty() || !lowered.starts_with(&prefix) || !seen.insert(lowered) {
            return;
        }
        let (insert, replace) = insert_text(&path, name, kind, dialect);
        result.options.push(Suggestion {
            name: name.to_owned(),
            detail: detail.to_owned(),
            insert,
            replace,
        });
    };
    if path.parts.is_empty() {
        if dialect == SqlDialect::BigQuery {
            add(&catalog.project, "GCP project", SuggestionKind::Project);
        }
        for namespace in &catalog.namespaces {
            add(
                namespace,
                if dialect == SqlDialect::BigQuery {
                    "dataset"
                } else {
                    "schema"
                },
                SuggestionKind::Identifier,
            );
        }
        if dialect != SqlDialect::BigQuery {
            for namespace in &catalog.namespaces {
                for table in catalog.tables.get(namespace).into_iter().flatten() {
                    add(&table.name, &table.kind, SuggestionKind::Identifier);
                }
            }
        }
        for reference in references(text, statement_tokens(tokens, pos), dialect) {
            let load = complete_columns(&reference.parts, catalog, &mut add);
            result.load = result.load.or(load);
        }
        if path.quote.is_none() {
            for keyword in keyword_texts()
                .filter(|keyword| keyword_kind_for(keyword, dialect.dialect()).is_some())
            {
                add(keyword, "keyword", SuggestionKind::Keyword);
            }
        }
    } else if path.parts == [catalog.project.as_str()] && dialect == SqlDialect::BigQuery {
        for namespace in &catalog.namespaces {
            add(namespace, "dataset", SuggestionKind::Identifier);
        }
    } else if let Some([namespace]) = unqualified_project(&path.parts, catalog) {
        let alias = (path.parts.len() == 1 && path.quote.is_none())
            .then(|| {
                references(text, statement_tokens(tokens, pos), dialect)
                    .into_iter()
                    .rev()
                    .find(|reference| {
                        reference.matches(namespace)
                            && (reference.alias.is_some()
                                || !catalog.namespaces.iter().any(|name| name == namespace))
                    })
            })
            .flatten();
        if let Some(reference) = alias {
            result.load = complete_columns(&reference.parts, catalog, &mut add);
        } else if let Some(tables) = catalog.tables.get(*namespace) {
            for table in tables {
                add(&table.name, &table.kind, SuggestionKind::Identifier);
            }
        } else if catalog.namespaces.iter().any(|item| item == namespace) {
            result.load = Some(LoadCatalog::Namespace((*namespace).to_owned()));
        }
    } else if matches!(unqualified_project(&path.parts, catalog), Some([_, _])) {
        result.load = complete_columns(&path.parts, catalog, &mut add);
    }
    result
        .options
        .sort_by_cached_key(|option| (option.detail == "keyword", option.name.to_lowercase()));
    result.options.truncate(100);
    result
}

#[derive(Clone, Copy)]
enum SuggestionKind {
    Project,
    Identifier,
    Column,
    Keyword,
}

fn insert_text(
    path: &CompletionPath<'_>,
    name: &str,
    kind: SuggestionKind,
    dialect: SqlDialect,
) -> (String, Range<usize>) {
    let simple = name
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
        && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_');
    let quote = match dialect {
        SqlDialect::BigQuery | SqlDialect::Mysql => '`',
        _ => '"',
    };
    if let Some((closer, unclosed)) = path.quote {
        let escaped = if dialect == SqlDialect::BigQuery {
            "\\`".to_owned()
        } else {
            format!("{closer}{closer}")
        };
        let mut inserted = name.replace(closer, &escaped);
        if unclosed {
            inserted.push(closer);
        }
        return (inserted, path.replace.clone());
    }
    let foldable = dialect != SqlDialect::Postgres || !name.chars().any(|ch| ch.is_uppercase());
    let reserved = keyword_kind_for(name, dialect.dialect()).is_some();
    if (simple && foldable && !reserved)
        || matches!(kind, SuggestionKind::Keyword | SuggestionKind::Project)
    {
        return (name.to_owned(), path.replace.clone());
    }
    if dialect == SqlDialect::BigQuery
        && matches!(kind, SuggestionKind::Identifier)
        && !path.parts.is_empty()
    {
        let reference = path
            .parts
            .iter()
            .copied()
            .chain([name])
            .collect::<Vec<_>>()
            .join(".");
        return (
            format!("`{}`", reference.replace('`', "\\`")),
            path.whole.clone(),
        );
    }
    let escaped = if dialect == SqlDialect::BigQuery {
        "\\`".to_owned()
    } else {
        format!("{quote}{quote}")
    };
    (
        format!("{quote}{}{quote}", name.replace(quote, &escaped)),
        path.replace.clone(),
    )
}

fn unqualified_project<'a, 'b>(
    parts: &'a [&'b str],
    catalog: &SqlCatalog,
) -> Option<&'a [&'b str]> {
    if parts.is_empty() {
        return None;
    }
    Some(
        if !catalog.project.is_empty() && parts[0] == catalog.project.as_str() {
            &parts[1..]
        } else {
            parts
        },
    )
}

fn add_columns(
    namespace: &str,
    table: &SqlTable,
    add: &mut impl FnMut(&str, &str, SuggestionKind),
) -> Option<LoadCatalog> {
    if let Some(columns) = &table.columns {
        for column in columns {
            add(column, "column", SuggestionKind::Column);
        }
        None
    } else {
        Some(LoadCatalog::Columns {
            namespace: namespace.to_owned(),
            table: table.name.clone(),
        })
    }
}

fn complete_columns(
    parts: &[&str],
    catalog: &SqlCatalog,
    add: &mut impl FnMut(&str, &str, SuggestionKind),
) -> Option<LoadCatalog> {
    if let Some((namespace, table)) = find_table(parts, catalog) {
        return add_columns(namespace, table, add);
    }
    let [namespace, _] = unqualified_project(parts, catalog)? else {
        return None;
    };
    if !catalog.tables.contains_key(*namespace)
        && catalog.namespaces.iter().any(|name| name == namespace)
    {
        Some(LoadCatalog::Namespace((*namespace).to_owned()))
    } else {
        None
    }
}

fn find_table<'a>(parts: &[&str], catalog: &'a SqlCatalog) -> Option<(&'a str, &'a SqlTable)> {
    match unqualified_project(parts, catalog)? {
        [table] => catalog.namespaces.iter().find_map(|namespace| {
            catalog
                .tables
                .get(namespace)?
                .iter()
                .find(|item| item.name == *table)
                .map(|table| (namespace.as_str(), table))
        }),
        [namespace, table] => {
            let (namespace, tables) = catalog.tables.get_key_value(*namespace)?;
            tables
                .iter()
                .find(|item| item.name == *table)
                .map(|table| (namespace.as_str(), table))
        }
        _ => None,
    }
}

struct Reference<'a> {
    parts: Vec<&'a str>,
    alias: Option<&'a str>,
}

impl Reference<'_> {
    fn matches(&self, name: &str) -> bool {
        self.alias
            .or_else(|| self.parts.last().copied())
            .is_some_and(|alias| alias.eq_ignore_ascii_case(name))
    }
}

fn references<'a>(text: &'a str, tokens: &[Token], dialect: SqlDialect) -> Vec<Reference<'a>> {
    let tokens = tokens
        .iter()
        .filter(|token| !token.kind.is_trivia())
        .collect::<Vec<_>>();
    let value = |token: &Token| &text[token.range.clone()];
    let identifier =
        |token: &Token| matches!(token.kind, SyntaxKind::IDENT | SyntaxKind::QUOTED_IDENT);
    let mut references = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if !["FROM", "JOIN", "UPDATE", "INTO"]
            .iter()
            .any(|keyword| value(token).eq_ignore_ascii_case(keyword))
        {
            continue;
        }
        let mut next = index + 1;
        let mut parts = Vec::new();
        while let Some(token) = tokens.get(next).filter(|token| identifier(token)) {
            if token.kind == SyntaxKind::QUOTED_IDENT {
                let quoted = identifier_name(text, token);
                if dialect == SqlDialect::BigQuery {
                    parts.extend(quoted.split('.'));
                } else {
                    parts.push(quoted);
                }
            } else {
                let mut end = token.range.end;
                while dialect == SqlDialect::BigQuery
                    && tokens.get(next + 1).is_some_and(|token| {
                        token.kind == SyntaxKind::MINUS && token.range.start == end
                    })
                    && tokens
                        .get(next + 2)
                        .is_some_and(|token| identifier(token) && token.range.start == end + 1)
                {
                    next += 2;
                    end = tokens[next].range.end;
                }
                parts.push(&text[token.range.start..end]);
            }
            next += 1;
            if !tokens
                .get(next)
                .is_some_and(|token| token.kind == SyntaxKind::DOT)
            {
                break;
            }
            next += 1;
        }
        if parts.is_empty() {
            continue;
        }
        if tokens
            .get(next)
            .is_some_and(|token| value(token).eq_ignore_ascii_case("AS"))
        {
            next += 1;
        }
        let alias = tokens
            .get(next)
            .filter(|token| identifier(token) && !matches!(token.color, SyntaxColor::Keyword))
            .map(|token| identifier_name(text, token));
        references.push(Reference { parts, alias });
    }
    references
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_statement_uses_selection_and_ignores_literal_delimiters() {
        let source = "-- note;\nSELECT 'a;b', $$x;y$$; /* between; */\nSELECT 2;  ";
        let tokens = tokens(source, SqlDialect::Postgres);
        assert_eq!(statement(source, &tokens, 0..0), "SELECT 'a;b', $$x;y$$;");
        let whitespace = source.find("between").unwrap();
        assert_eq!(
            statement(source, &tokens, whitespace..whitespace),
            "SELECT 'a;b', $$x;y$$;"
        );
        assert_eq!(
            statement(source, &tokens, source.len()..source.len()),
            "SELECT 2;"
        );
        let selection = source.find("'a;b'").unwrap();
        assert_eq!(
            statement(source, &tokens, selection..selection + 5),
            "'a;b'"
        );
    }

    #[test]
    fn google_sql_preserves_full_paths_and_replaces_only_the_current_segment() {
        let dialect = SqlDialect::BigQuery;
        let catalog = SqlCatalog {
            project: "example-data-project".into(),
            namespaces: vec!["consumption".into()],
            tables: HashMap::from([(
                "consumption".into(),
                vec![SqlTable {
                    name: "employee_assignment".into(),
                    kind: "table".into(),
                    columns: None,
                }],
            )]),
        };
        let complete = |source: &str, position: usize| {
            completions(
                source,
                &tokens(source, dialect),
                position,
                false,
                dialect,
                &catalog,
            )
        };
        let source = "SELECT * FROM example-data-pro";
        assert_eq!(
            complete(source, source.len()).options[0].name,
            "example-data-project"
        );
        let source = "SELECT * FROM example-data-project.";
        assert_eq!(
            complete(source, source.len()).options[0].name,
            "consumption"
        );
        for path in ["consumption.", "example-data-project.consumption."] {
            let source = format!("SELECT * FROM `{path}employee_old`");
            let start = source.find("employee_old").unwrap();
            let suggestion = &complete(&source, start + "employee".len()).options[0];
            assert_eq!(suggestion.replace, start..source.len() - 1);
            assert_eq!(suggestion.insert, "employee_assignment");
        }
        for source in [
            "-- example-data-project.",
            "# example-data-project.",
            "SELECT \"example-data-project.",
        ] {
            assert!(
                complete(source, source.len()).options.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn google_sql_requests_the_dataset_then_the_qualified_tables_columns() {
        let dialect = SqlDialect::BigQuery;
        let mut catalog = SqlCatalog {
            project: "p-name".into(),
            namespaces: vec!["sales".into(), "staff".into()],
            ..Default::default()
        };
        let complete = |source: &str, position: usize, catalog: &SqlCatalog| {
            completions(
                source,
                &tokens(source, dialect),
                position,
                false,
                dialect,
                catalog,
            )
        };
        let source = "SELECT * FROM p-name.sales.";
        assert_eq!(
            complete(source, source.len(), &catalog).load,
            Some(LoadCatalog::Namespace("sales".into()))
        );
        for (dataset, columns) in [("sales", None), ("staff", Some(vec!["Department".into()]))] {
            catalog.tables.insert(
                dataset.into(),
                vec![SqlTable {
                    name: "Orders".into(),
                    kind: "table".into(),
                    columns,
                }],
            );
        }
        let source = "SELECT o. FROM `p-name.sales.Orders` AS o";
        let position = source.find("o.").unwrap() + 2;
        assert_eq!(
            complete(source, position, &catalog).load,
            Some(LoadCatalog::Columns {
                namespace: "sales".into(),
                table: "Orders".into()
            })
        );
        catalog.tables.get_mut("sales").unwrap()[0].columns = Some(vec!["Date".into()]);
        assert_eq!(complete(source, position, &catalog).options[0].name, "Date");
    }

    #[test]
    fn completion_scopes_quoted_identifiers_and_aliases_to_the_current_statement() {
        let dialect = SqlDialect::Postgres;
        let catalog = SqlCatalog {
            namespaces: vec!["Sales".into(), "staff".into()],
            tables: HashMap::from([
                (
                    "Sales".into(),
                    vec![SqlTable {
                        name: "Order Items".into(),
                        kind: "table".into(),
                        columns: Some(vec!["Date Added".into()]),
                    }],
                ),
                (
                    "staff".into(),
                    vec![SqlTable {
                        name: "employees".into(),
                        kind: "table".into(),
                        columns: Some(vec!["Department".into()]),
                    }],
                ),
            ]),
            ..Default::default()
        };
        let source =
            "SELECT o. FROM \"Sales\".\"Order Items\" AS o; SELECT o. FROM staff.employees AS o";
        let position = source.find("o.").unwrap() + 2;
        let result = completions(
            source,
            &tokens(source, dialect),
            position,
            false,
            dialect,
            &catalog,
        );
        assert_eq!(result.options.len(), 1);
        assert_eq!(result.options[0].insert, "\"Date Added\"");
        let source = "SELECT * FROM \"Sales\".\"Or";
        let result = completions(
            source,
            &tokens(source, dialect),
            source.len(),
            false,
            dialect,
            &catalog,
        );
        assert_eq!(result.options[0].insert, "Order Items\"");
    }

    #[test]
    fn formatter_handles_all_supported_dialects() {
        for (dialect, sql, value) in [
            (
                SqlDialect::Postgres,
                "select \"Order\"::text from sales.orders;",
                "\"Order\"::text",
            ),
            (
                SqlDialect::Mysql,
                "select `Order` from `order items`;",
                "`order items`",
            ),
            (
                SqlDialect::Sqlite,
                "select [Order] from [order items];",
                "[order items]",
            ),
            (
                SqlDialect::BigQuery,
                "select x from `example-project.sales.orders`;",
                "`example-project.sales.orders`",
            ),
        ] {
            let result = format_sql(sql, dialect).unwrap();
            assert!(result.starts_with("SELECT"), "{result}");
            assert!(result.contains(value), "{result}");
            assert!(result.ends_with(';'), "{result}");
        }
    }
}
