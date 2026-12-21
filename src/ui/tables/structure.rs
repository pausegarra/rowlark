use std::rc::Rc;

use gpui::{prelude::*, *};

use crate::context::workspace::domain::{
    ColumnSettings, Design, DesignColumn, DesignItem, Engine, SchemaChange, SchemaPreview,
    SchemaSection,
};

use super::{
    environment_name, finish_job,
    grid::{clamp_width, sidebar_resizer},
    widgets::{
        button, check, dialog, dialog_body, dialog_footer, empty, icon, mono, segment,
        titled_field, tooltip, warning, Button,
    },
    Browse, Palette, SqlEditor, SqlEditorEvent, TableEvent, TablePane,
};

const SECTIONS: [(SchemaSection, &str, &str, &str); 3] = [
    (SchemaSection::Columns, "Columns", "column", "columns-3"),
    (SchemaSection::Indexes, "Indexes", "index", "list-tree"),
    (
        SchemaSection::Constraints,
        "Keys & constraints",
        "constraint",
        "key-round",
    ),
];

fn section_info(section: SchemaSection) -> (&'static str, &'static str, &'static str) {
    SECTIONS
        .iter()
        .find(|(kind, _, _, _)| *kind == section)
        .map(|&(_, label, singular, glyph)| (label, singular, glyph))
        .expect("schema section exists")
}

fn column_types(engine: Engine) -> &'static [&'static str] {
    match engine {
        Engine::Postgres => &[
            "text",
            "integer",
            "bigint",
            "boolean",
            "numeric",
            "varchar(255)",
            "date",
            "timestamp",
            "timestamptz",
            "uuid",
            "jsonb",
        ],
        Engine::Mysql => &[
            "varchar(255)",
            "int",
            "bigint",
            "boolean",
            "decimal(10,2)",
            "text",
            "date",
            "datetime",
            "timestamp",
            "json",
        ],
        Engine::Sqlite => &["TEXT", "INTEGER", "REAL", "BLOB", "NUMERIC", "ANY"],
        Engine::Bigquery => &[
            "STRING",
            "INT64",
            "FLOAT64",
            "BOOL",
            "NUMERIC",
            "DATE",
            "TIMESTAMP",
            "JSON",
            "ARRAY<STRING>",
        ],
    }
}

fn kinds(engine: Engine, section: SchemaSection) -> &'static [&'static str] {
    if section == SchemaSection::Indexes {
        match engine {
            Engine::Postgres | Engine::Sqlite => &["Index", "Unique"],
            Engine::Mysql => &["Index", "Unique", "Full-text", "Spatial"],
            Engine::Bigquery => &["Search", "Vector"],
        }
    } else if engine == Engine::Bigquery {
        &["Primary key", "Foreign key"]
    } else {
        &["Primary key", "Foreign key", "Unique", "Check"]
    }
}

enum Choice<'a> {
    Column(&'a DesignColumn),
    Entry(&'a DesignItem),
}

impl Choice<'_> {
    fn original(&self) -> &str {
        match self {
            Self::Column(column) => &column.column.name,
            Self::Entry(entry) => &entry.id,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Column(column) => &column.column.name,
            Self::Entry(entry) => &entry.name,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Entry(entry) if entry.name.is_empty() => &entry.kind,
            _ => self.name(),
        }
    }

    fn definition(&self) -> Option<&str> {
        match self {
            Self::Column(column) => column.definition.as_deref(),
            Self::Entry(entry) => Some(&entry.definition),
        }
    }

    fn editable(&self) -> bool {
        match self {
            Self::Column(_) => true,
            Self::Entry(entry) => entry.editable,
        }
    }
}

fn selected<'a>(
    design: &'a Design,
    section: SchemaSection,
    selection: Option<&str>,
) -> Option<Choice<'a>> {
    let selection = selection?;
    if section == SchemaSection::Columns {
        design
            .columns
            .iter()
            .find(|column| column.column.name == selection)
            .map(Choice::Column)
    } else {
        design_items(design, section)
            .iter()
            .find(|entry| entry.id == selection)
            .map(Choice::Entry)
    }
}

fn design_items(design: &Design, section: SchemaSection) -> &[DesignItem] {
    if section == SchemaSection::Indexes {
        &design.indexes
    } else {
        &design.constraints
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Kind,
    DataType,
    Columns,
}

#[derive(Clone, Copy)]
enum Field {
    Name,
    DataType,
    Default,
    Description,
    Generation,
    Conversion,
    Reference,
    ReferenceColumns,
    Expression,
    Sql,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::DataType => "Data type",
            Self::Default => "Default expression",
            Self::Description => "Description",
            Self::Generation => "Generation clause",
            Self::Conversion => "Conversion expression (USING)",
            Self::Reference => "Referenced table",
            Self::ReferenceColumns => "Referenced columns",
            Self::Expression => "Check expression",
            Self::Sql => "SQL definition",
        }
    }
}

pub(super) struct SchemaDialog {
    section: SchemaSection,
    revision: String,
    title: String,
    original: Option<String>,
    column_type: Option<String>,
    raw_column: bool,
    kind: String,
    owner: Option<String>,
    drop: bool,
    manual: bool,
    nullable: bool,
    allow_required: bool,
    fields: [Entity<SqlEditor>; 10],
    keys: Vec<String>,
    key: Option<String>,
    menu: Option<Menu>,
    preview: Option<SchemaPreview>,
    preview_text: Option<Entity<SqlEditor>>,
    stale: bool,
    _subscriptions: Vec<Subscription>,
}

impl SchemaDialog {
    fn field(&self, field: Field) -> Entity<SqlEditor> {
        self.fields[field as usize].clone()
    }

    fn value<'a>(&'a self, field: Field, cx: &'a App) -> &'a str {
        self.fields[field as usize].read(cx).text()
    }

    fn write(&self, field: Field, text: String, cx: &mut App) {
        self.fields[field as usize].update(cx, |input, cx| input.set_text(text, cx));
    }

    pub(super) fn close_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        for field in &self.fields {
            field.update(cx, |input, cx| input.set_palette(palette, cx));
        }
        if let Some(preview) = &self.preview_text {
            preview.update(cx, |input, cx| input.set_palette(palette, cx));
        }
    }

    fn settings(&self, engine: Engine, cx: &App) -> ColumnSettings {
        let extra = self.value(Field::Generation, cx).to_owned();
        let generated = engine == Engine::Postgres
            && extra
                .trim()
                .split_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("generated"));
        ColumnSettings {
            data_type: self.value(Field::DataType, cx).to_owned(),
            nullable: self.nullable,
            default_sql: if generated {
                String::new()
            } else {
                self.value(Field::Default, cx).to_owned()
            },
            description: self.value(Field::Description, cx).to_owned(),
            extra,
            using_sql: self.value(Field::Conversion, cx).to_owned(),
        }
    }

    fn needs_columns(&self) -> bool {
        self.section == SchemaSection::Indexes
            || matches!(self.kind.as_str(), "Primary key" | "Unique" | "Foreign key")
    }

    fn unnamed(&self, engine: Engine) -> bool {
        self.section == SchemaSection::Constraints
            && (engine == Engine::Sqlite
                || matches!(engine, Engine::Mysql | Engine::Bigquery) && self.kind == "Primary key")
    }

    fn missing(&self, engine: Engine, cx: &App) -> bool {
        if self.drop {
            return false;
        }
        let empty = |field| self.value(field, cx).trim().is_empty();
        if !self.unnamed(engine) && empty(Field::Name) {
            return true;
        }
        if self.manual {
            return empty(Field::Sql)
                && !(self.section == SchemaSection::Columns && engine == Engine::Sqlite);
        }
        if self.section == SchemaSection::Columns {
            return empty(Field::DataType);
        }
        self.needs_columns() && self.keys.is_empty()
            || self.kind == "Foreign key"
                && (empty(Field::Reference) || empty(Field::ReferenceColumns))
            || self.kind == "Check" && empty(Field::Expression)
    }

    fn definition(&self, engine: Engine, cx: &App) -> String {
        if self.section == SchemaSection::Columns {
            let settings = self.settings(engine, cx);
            let mut definition = settings.data_type;
            if !settings.nullable {
                definition.push_str(" NOT NULL");
            }
            if !settings.default_sql.is_empty() {
                definition.push_str(" DEFAULT ");
                definition.push_str(&settings.default_sql);
            }
            if !settings.extra.is_empty() {
                definition.push(' ');
                definition.push_str(&settings.extra);
            }
            if engine == Engine::Mysql && !settings.description.is_empty() {
                let description = settings
                    .description
                    .replace('\\', "\\\\")
                    .replace('\'', "''");
                definition.push_str(&format!(" COMMENT '{description}'"));
            }
            return definition;
        }
        let list = self
            .keys
            .iter()
            .map(|name| identifier(engine, name))
            .collect::<Vec<_>>()
            .join(", ");
        if self.section == SchemaSection::Indexes {
            return if engine == Engine::Bigquery && self.kind == "Vector" {
                format!("({list}) OPTIONS (index_type='IVF', distance_type='COSINE')")
            } else {
                format!("({list})")
            };
        }
        let enforcement = if engine == Engine::Bigquery {
            " NOT ENFORCED"
        } else {
            ""
        };
        match self.kind.as_str() {
            "Foreign key" => format!(
                "FOREIGN KEY ({list}) REFERENCES {} ({}){enforcement}",
                self.value(Field::Reference, cx).trim(),
                self.value(Field::ReferenceColumns, cx).trim()
            ),
            "Unique" => format!("UNIQUE ({list})"),
            "Check" => format!("CHECK ({})", self.value(Field::Expression, cx)),
            _ => format!("PRIMARY KEY ({list}){enforcement}"),
        }
    }

    fn change(&self, engine: Engine, cx: &App) -> SchemaChange {
        let uses_sql = self.section != SchemaSection::Columns || self.raw_column;
        SchemaChange {
            section: self.section,
            original: self.original.clone(),
            name: self.value(Field::Name, cx).to_owned(),
            definition: if !uses_sql {
                String::new()
            } else if self.manual {
                self.value(Field::Sql, cx).to_owned()
            } else {
                self.definition(engine, cx)
            },
            kind: self.kind.clone(),
            drop: self.drop,
            column: (self.section == SchemaSection::Columns && !self.raw_column)
                .then(|| self.settings(engine, cx)),
            revision: Some(self.revision.clone()),
        }
    }
}

fn identifier(engine: Engine, name: &str) -> String {
    if engine == Engine::Bigquery {
        return format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"));
    }
    let quote = if engine == Engine::Mysql { '`' } else { '"' };
    format!(
        "{quote}{}{quote}",
        name.replace(quote, &format!("{quote}{quote}"))
    )
}

enum SchemaResult {
    Preview(SchemaPreview),
    Applied,
}

impl TablePane {
    fn select_section(&mut self, section: SchemaSection, cx: &mut Context<Self>) {
        if self.has_dialog() || self.section == section {
            return;
        }
        self.section = section;
        self.structure_selection = None;
        self.structure_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn open_schema(&mut self, edit: bool, drop: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.controls_locked() || !self.online {
            return;
        }
        let Some(design) = &self.design else {
            return;
        };
        let section = self.section;
        if !design.editable || section == SchemaSection::Indexes && design.index_error.is_some() {
            return;
        }
        let choice = if edit {
            selected(design, section, self.structure_selection.as_deref())
        } else {
            None
        };
        if edit && !choice.as_ref().is_some_and(Choice::editable) {
            return;
        }
        let engine = self.profile.engine;
        let raw_column = matches!(engine, Engine::Mysql | Engine::Sqlite);
        let column = match choice.as_ref() {
            Some(Choice::Column(column)) => Some(*column),
            _ => None,
        };
        let entry = match choice.as_ref() {
            Some(Choice::Entry(entry)) => Some(*entry),
            _ => None,
        };
        let name = choice.as_ref().map_or("", Choice::name).to_owned();
        let original = choice.as_ref().map(|choice| choice.original().to_owned());
        let definition = choice
            .as_ref()
            .and_then(Choice::definition)
            .unwrap_or_default()
            .to_owned();
        let kind = entry
            .map(|entry| entry.kind.clone())
            .unwrap_or_else(|| kinds(engine, section)[0].to_owned());
        let itype = column.map(|column| column.column.data_type.clone());
        let default = column
            .and_then(|column| column.default_sql.clone())
            .unwrap_or_default();
        let description = column
            .and_then(|column| column.column.description.clone())
            .unwrap_or_default();
        let generation = column
            .and_then(|column| column.extra.clone())
            .unwrap_or_default();
        let nullable = column.is_none_or(|column| column.column.nullable);
        let (_, singular, _) = section_info(section);
        let title = if drop {
            let name = choice.as_ref().map_or(singular, Choice::title);
            format!("Delete {name}?")
        } else {
            format!("{} {singular}", if edit { "Edit" } else { "Add" })
        };
        let unnamed = section == SchemaSection::Constraints
            && (engine == Engine::Sqlite
                || matches!(engine, Engine::Mysql | Engine::Bigquery) && kind == "Primary key");
        let p = self.palette;
        let make = |field: Field, value: String, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = if matches!(field, Field::Sql) {
                    SqlEditor::text_area(value, hint, cx)
                } else {
                    SqlEditor::field(value, hint, false, cx)
                };
                input.set_label(field.label(), cx);
                input.set_palette(p, cx);
                input
            })
        };
        let fields = [
            make(Field::Name, name, if unnamed { "Optional" } else { "" }, cx),
            make(
                Field::DataType,
                itype
                    .clone()
                    .unwrap_or_else(|| column_types(engine)[0].into()),
                "",
                cx,
            ),
            make(Field::Default, default, "No default", cx),
            make(Field::Description, String::new(), "", cx),
            make(Field::Generation, generation, "Optional", cx),
            make(Field::Conversion, String::new(), "", cx),
            make(Field::Reference, String::new(), "schema.table", cx),
            make(Field::ReferenceColumns, String::new(), "id, version", cx),
            make(Field::Expression, String::new(), "amount >= 0", cx),
            make(
                Field::Sql,
                definition,
                match section {
                    SchemaSection::Columns => "TEXT NOT NULL DEFAULT …",
                    SchemaSection::Indexes => "(column_name)",
                    SchemaSection::Constraints => "CHECK (amount >= 0)",
                },
                cx,
            ),
        ];
        fields[Field::Description as usize].update(cx, |input, cx| input.set_text(description, cx));
        let subscriptions = fields
            .iter()
            .enumerate()
            .map(|(index, input)| {
                cx.subscribe_in(
                    input,
                    window,
                    move |view, _, event, window, cx| match event {
                        SqlEditorEvent::Submit => view.submit_schema(window, cx),
                        SqlEditorEvent::Changed(text) => {
                            if index == Field::Generation as usize {
                                if let Some(schema) = &view.schema {
                                    let generated = text
                                        .split_whitespace()
                                        .next()
                                        .is_some_and(|word| word.eq_ignore_ascii_case("generated"));
                                    let field = schema.field(Field::Default);
                                    field.update(cx, |input, cx| {
                                        if generated {
                                            input.set_text(String::new(), cx);
                                        }
                                        input.set_editable(!generated, cx);
                                    });
                                }
                            }
                            cx.notify();
                        }
                        _ => {}
                    },
                )
            })
            .collect();
        let dialog = SchemaDialog {
            section,
            title,
            original,
            column_type: itype,
            raw_column,
            kind,
            owner: entry.and_then(|entry| entry.owner.clone()),
            drop,
            manual: entry.is_some() || column.is_some() && raw_column,
            nullable,
            allow_required: engine != Engine::Bigquery || !nullable,
            revision: design.revision.clone(),
            fields,
            keys: Vec::new(),
            key: None,
            menu: None,
            preview: None,
            preview_text: None,
            stale: false,
            _subscriptions: subscriptions,
        };
        if engine == Engine::Postgres
            && dialog
                .value(Field::Generation, cx)
                .split_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("generated"))
        {
            dialog
                .field(Field::Default)
                .update(cx, |input, cx| input.set_editable(false, cx));
        }
        self.restore_focus = window.focused(cx);
        if drop {
            window.focus(&self.dialog_focus, cx);
        } else {
            window.focus(&dialog.field(Field::Name).focus_handle(cx), cx);
        }
        self.write_error.clear();
        self.schema = Some(dialog);
        cx.emit(TableEvent::Busy);
        cx.notify();
    }

    fn submit_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing || !self.active || !self.online {
            return;
        }
        let Some(schema) = &self.schema else {
            return;
        };
        if schema.missing(self.profile.engine, cx) || schema.stale {
            return;
        }
        let change = schema.change(self.profile.engine, cx);
        let approved = schema.preview.as_ref().map(|preview| SchemaPreview {
            revision: preview.revision.clone(),
            statements: preview.statements.clone(),
        });
        self.writing = true;
        self.write_error.clear();
        for field in &schema.fields {
            field.update(cx, |input, cx| input.set_editable(false, cx));
        }
        cx.emit(TableEvent::Busy);
        let service = self.service.clone();
        let object = self.object.clone();
        let id = self.profile.id.clone();
        let job = self.runtime.spawn(async move {
            if let Some(approved) = approved {
                service
                    .apply_schema(&id, &object, &change, &approved, true)
                    .await
                    .map(|_| SchemaResult::Applied)
            } else {
                service
                    .preview_schema(&id, &object, &change)
                    .await
                    .map(SchemaResult::Preview)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = finish_job(job).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.writing = false;
                if let Some(schema) = &view.schema {
                    let generated = view.profile.engine == Engine::Postgres
                        && schema
                            .value(Field::Generation, cx)
                            .split_whitespace()
                            .next()
                            .is_some_and(|word| word.eq_ignore_ascii_case("generated"));
                    for (index, field) in schema.fields.iter().enumerate() {
                        field.update(cx, |input, cx| {
                            input.set_editable(!generated || index != Field::Default as usize, cx)
                        });
                    }
                }
                match result {
                    Ok(SchemaResult::Preview(preview)) => {
                        if let Some(schema) = &mut view.schema {
                            let text = preview
                                .statements
                                .iter()
                                .map(|sql| {
                                    if sql.trim_end().ends_with(';') {
                                        sql.clone()
                                    } else {
                                        format!("{sql};")
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("\n\n");
                            let p = view.palette;
                            let editor = cx.new(|cx| {
                                let mut editor = SqlEditor::text_area(text, "", cx);
                                editor.set_label("SQL to apply", cx);
                                editor.set_editable(false, cx);
                                editor.set_palette(p, cx);
                                editor
                            });
                            window.focus(&editor.focus_handle(cx), cx);
                            schema.preview_text = Some(editor);
                            schema.preview = Some(preview);
                        }
                    }
                    Ok(SchemaResult::Applied) => {
                        view.close_editor(window, cx);
                        view.reset_after_schema(cx);
                    }
                    Err(error) => {
                        view.write_error = error.message;
                        if matches!(error.code, "partialSchemaChange" | "changed") {
                            if let Some(schema) = &mut view.schema {
                                schema.preview = None;
                                schema.preview_text = None;
                                schema.stale = true;
                            }
                            view.reset_after_schema(cx);
                        }
                    }
                }
                cx.emit(TableEvent::Busy);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reset_after_schema(&mut self, cx: &mut Context<Self>) {
        self.structure_selection = None;
        self.page = None;
        self.options = Browse::default();
        self.offsets.clear();
        self.filter = None;
        self.grid.reset();
        self.load(cx);
    }

    fn resize_details(&mut self, width: Option<f32>, _: &mut Window, cx: &mut Context<Self>) {
        self.set_panel_width("schema-details", width, cx);
        cx.emit(TableEvent::WidthChanged {
            panel: "schema-details",
            width,
        });
    }

    pub(super) fn render_structure(&self, design: &Design, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let section = self.section;
        let current = section_info(section);
        let columns = section == SchemaSection::Columns;
        let items = design_items(design, section);
        let choice = selected(design, section, self.structure_selection.as_deref());
        let index_error = if section == SchemaSection::Indexes {
            design.index_error.as_deref()
        } else {
            None
        };
        let editable =
            design.editable && !self.loading && index_error.is_none() && !self.controls_locked();
        let can_edit_choice = editable && choice.as_ref().is_some_and(Choice::editable);
        let narrow = self.content_width <= px(580.);
        let toolbar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(7.))
            .px(px(13.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.border)
            .child(segment(p).children(SECTIONS.iter().enumerate().map(
                |(index, &(kind, label, _, glyph))| {
                    let count = if kind == SchemaSection::Columns {
                        design.columns.len()
                    } else {
                        design_items(design, kind).len()
                    };
                    button(
                        ("schema-section", index),
                        label,
                        Some(glyph),
                        Button::Segment(kind == section),
                        self.has_dialog(),
                        p,
                        cx.listener(move |view, _, _, cx| view.select_section(kind, cx)),
                    )
                    .when(
                        kind != SchemaSection::Indexes || design.index_error.is_none(),
                        |el| {
                            el.child(
                                div()
                                    .font(mono())
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child(count.to_string()),
                            )
                        },
                    )
                },
            )))
            .child(div().flex_1())
            .when(!design.editable, |el| el.child(read_only("Read only", p)))
            .when(design.editable, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(button(
                            "schema-edit",
                            "Edit",
                            Some("pencil"),
                            Button::Secondary,
                            !can_edit_choice,
                            p,
                            cx.listener(|view, _, window, cx| {
                                view.open_schema(true, false, window, cx)
                            }),
                        ))
                        .child(button(
                            "schema-delete",
                            "Delete",
                            Some("trash-2"),
                            Button::Secondary,
                            !can_edit_choice,
                            p,
                            cx.listener(|view, _, window, cx| {
                                view.open_schema(true, true, window, cx)
                            }),
                        ))
                        .child(
                            button(
                                "schema-add",
                                format!("Add {}", current.1),
                                Some("plus"),
                                Button::Primary,
                                !editable,
                                p,
                                cx.listener(|view, _, window, cx| {
                                    view.open_schema(false, false, window, cx)
                                }),
                            )
                            .h(px(29.)),
                        ),
                )
            });
        let schema_items = if let Some(error) = index_error {
            div()
                .flex_1()
                .p(px(13.))
                .child(warning(error.to_owned(), p, true))
        } else if (columns && design.columns.is_empty()) || (!columns && items.is_empty()) {
            empty(
                current.2,
                match section {
                    SchemaSection::Columns => "No columns",
                    SchemaSection::Indexes => "No indexes",
                    SchemaSection::Constraints => "No keys or constraints",
                },
                None,
                p,
            )
        } else {
            self.render_structure_list(design, section, columns, editable, cx)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(toolbar)
            .children(design.description.as_ref().map(|text| {
                div()
                    .px(px(13.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(px(12.))
                    .text_color(p.secondary)
                    .child(text.clone())
            }))
            .child(
                div()
                    .flex()
                    .when(narrow, |el| el.flex_col())
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(schema_items)
                    .children(choice.map(|choice| self.render_details(choice, design, narrow, cx))),
            )
    }

    fn render_structure_list(
        &self,
        design: &Design,
        section: SchemaSection,
        columns: bool,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let widths: &[(&str, f32)] = if columns {
            &[
                ("Name", 136.),
                ("Type", 123.),
                ("Nullable", 73.),
                ("Default", 116.),
                ("Extra", 116.),
                ("Description", 116.),
            ]
        } else {
            &[("Name", 119.), ("Type", 105.), ("Definition", 216.)]
        };
        let headers = widths.iter().enumerate().map(|(index, (label, width))| {
            structure_cell(*width, index + 1 != widths.len(), p)
                .font_weight(FontWeight::SEMIBOLD)
                .child(*label)
        });
        let mut rows = Vec::new();
        if columns {
            for (index, column) in design.columns.iter().enumerate() {
                let cells = [
                    shown(&column.column.data_type).to_owned(),
                    if column.column.nullable {
                        "Yes".into()
                    } else {
                        "No".into()
                    },
                    column.default_sql.as_deref().unwrap_or("—").into(),
                    column.extra.as_deref().unwrap_or("—").into(),
                    shown(column.column.description.as_deref().unwrap_or("")).into(),
                ];
                rows.push(self.structure_row(
                    index,
                    Choice::Column(column),
                    column.column.primary,
                    &cells,
                    widths,
                    editable,
                    cx,
                ));
            }
        } else {
            for (index, entry) in design_items(design, section).iter().enumerate() {
                let cells = [entry.kind.clone(), entry.definition.clone()];
                rows.push(self.structure_row(
                    index,
                    Choice::Entry(entry),
                    entry.kind == "Primary key",
                    &cells,
                    widths,
                    editable && entry.editable,
                    cx,
                ));
            }
        }
        div().flex_1().min_h_0().min_w_0().child(
            div()
                .id("structure-horizontal")
                .size_full()
                .overflow_x_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .min_w(px(if columns { 680. } else { 440. }))
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .h(px(37.))
                                .border_b_1()
                                .border_color(p.strong)
                                .bg(p.panel)
                                .children(headers),
                        )
                        .child(
                            div()
                                .id("structure-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&self.structure_scroll)
                                .children(rows),
                        ),
                ),
        )
    }

    fn structure_row(
        &self,
        index: usize,
        choice: Choice<'_>,
        primary: bool,
        cells: &[String],
        widths: &[(&str, f32)],
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let active = self.structure_selection.as_deref() == Some(choice.original());
        let item = choice.original().to_owned();
        div()
            .id(("structure-row", index))
            .role(Role::Row)
            .aria_selected(active)
            .aria_label(choice.title().to_owned())
            .flex()
            .items_center()
            .h(px(34.))
            .border_b_1()
            .border_color(p.border)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .bg(if active {
                p.selected
            } else if index % 2 == 1 {
                p.deep
            } else {
                p.surface
            })
            .hover(move |el| el.bg(p.hover))
            .focus_visible(move |el| el.bg(p.selection))
            .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                view.structure_selection = Some(item.clone());
                if editable && event.click_count() == 2 {
                    view.open_schema(true, false, window, cx);
                }
                cx.notify();
            }))
            .child(
                structure_cell(widths[0].1, true, p)
                    .text_color(p.accent_text)
                    .font_weight(FontWeight::MEDIUM)
                    .gap(px(6.))
                    .when(primary, |el| el.child(icon("key-round", 13., p.yellow)))
                    .child(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .child(choice.title().to_owned()),
                    ),
            )
            .children(cells.iter().enumerate().map(|(index, text)| {
                let cell = structure_cell(widths[index + 1].1, index + 1 < cells.len(), p)
                    .id(("structure-cell", index))
                    .when(
                        self.section == SchemaSection::Columns && matches!(index, 0 | 2)
                            || self.section != SchemaSection::Columns && index == 1,
                        |el| el.font(mono()).text_size(px(11.)).text_color(p.secondary),
                    )
                    .child(div().min_w_0().text_ellipsis().child(text.clone()));
                tooltip(cell, text.clone(), p)
            }))
    }

    fn render_details(
        &self,
        choice: Choice<'_>,
        design: &Design,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let detail = match &choice {
            Choice::Column(column) => vec![
                ("Type", shown(&column.column.data_type)),
                (
                    "Nullable",
                    if column.column.nullable { "Yes" } else { "No" },
                ),
                ("Default", column.default_sql.as_deref().unwrap_or("—")),
                ("Extra", shown(column.extra.as_deref().unwrap_or(""))),
                (
                    "Description",
                    shown(column.column.description.as_deref().unwrap_or("")),
                ),
            ],
            Choice::Entry(entry) => {
                let mut detail = vec![("Type", entry.kind.as_str())];
                if let Some(owner) = &entry.owner {
                    detail.push(("Column", owner.as_str()));
                }
                detail
            }
        };
        let available = f32::from(self.content_width);
        let maximum = (available * 0.55).floor().min(640.);
        let width = clamp_width(
            self.details_resize
                .width()
                .or(self.details_width)
                .unwrap_or_else(|| {
                    if self.compact {
                        (available * 0.35).min(180.)
                    } else {
                        (available * 0.30).min(238.)
                    }
                }),
            maximum,
        );
        let body = div()
            .id("design-details")
            .role(Role::Complementary)
            .aria_label("Selected definition")
            .p(px(13.))
            .overflow_y_scroll()
            .when(!narrow, |el| el.h_full())
            .when(narrow, |el| el.max_h(px(135.)))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(choice.title().to_owned()),
            )
            .child(
                div()
                    .py(px(12.))
                    .children(detail.into_iter().map(|(label, value)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .py(px(6.))
                            .border_t_1()
                            .border_color(p.border)
                            .child(div().text_size(px(11.)).text_color(p.muted).child(label))
                            .child(div().text_size(px(12.)).child(value.to_owned()))
                    })),
            )
            .children(
                choice
                    .definition()
                    .filter(|text| !text.is_empty())
                    .map(|text| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.muted)
                                    .child("Definition"),
                            )
                            .child(
                                div()
                                    .p(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.input)
                                    .font(mono())
                                    .text_size(px(11.))
                                    .child(text.to_owned()),
                            )
                    }),
            )
            .when(!choice.editable(), |el| {
                el.child(div().mt(px(10.)).child(read_only(
                    if design.editable && self.section == SchemaSection::Indexes {
                        "Managed by a constraint"
                    } else {
                        "Read only"
                    },
                    p,
                )))
            });
        div()
            .relative()
            .flex_none()
            .bg(p.deep)
            .border_color(p.border)
            .when(narrow, |el| el.w_full().border_t_1())
            .when(!narrow, |el| el.w(px(width)).h_full().border_l_1())
            .child(body)
            .when(!narrow, |el| {
                el.child(sidebar_resizer(
                    "schema-details-resizer",
                    width,
                    maximum,
                    p,
                    Rc::clone(&self.details_resize),
                    cx,
                    Self::resize_details,
                ))
            })
    }

    pub(super) fn render_schema_dialog(
        &self,
        schema: &SchemaDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Deferred {
        let p = self.palette;
        let (_, subject, _) = section_info(schema.section);
        let engine = self.profile.engine;
        let reviewing = schema.preview.is_some();
        let partial = schema
            .preview
            .as_ref()
            .is_some_and(|preview| engine == Engine::Bigquery && preview.statements.len() > 1);
        let mut warnings = Vec::new();
        if schema.drop {
            warnings.push(if schema.section == SchemaSection::Columns {
                "Deleting this column removes its data.".into()
            } else {
                format!("This will remove the selected {subject} from the table.")
            });
        }
        if reviewing && self.production() {
            warnings.push("This change runs on a production connection.".into());
        }
        if partial {
            warnings.push("BigQuery applies these statements separately. If one fails, earlier changes remain.".into());
        }
        let body = dialog_body()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pb(px(10.))
                    .mb(px(3.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{}.{}", self.object.namespace, self.object.name)),
                    )
                    .child(div().text_size(px(11.)).text_color(p.muted).child(format!(
                        "{} · {}",
                        self.profile.name,
                        environment_name(&self.profile.environment)
                    ))),
            )
            .when(!warnings.is_empty(), |el| {
                el.child(warning(warnings.join("\n"), p, false))
            })
            .children(
                schema
                    .preview_text
                    .as_ref()
                    .map(|sql| titled_field("SQL to apply", div().h(px(185.)).child(sql.clone()))),
            )
            .when(!reviewing && !schema.drop, |el| {
                el.child(self.render_schema_form(schema, cx))
            })
            .when(!self.write_error.is_empty(), |el| {
                el.child(warning(self.write_error.clone(), p, true))
            });
        let submit_label = if self.writing {
            if reviewing {
                "Applying…".into()
            } else {
                "Preparing…".into()
            }
        } else if reviewing {
            if schema.drop {
                format!("Delete {subject}")
            } else {
                "Apply change".into()
            }
        } else {
            "Review SQL".into()
        };
        let footer = dialog_footer(p)
            .when(reviewing, |el| {
                el.child(div().mr_auto().child(button(
                    "back-schema",
                    "Back",
                    Some("arrow-left"),
                    Button::Text,
                    self.writing,
                    p,
                    cx.listener(|view, _, window, cx| {
                        if let Some(schema) = &mut view.schema {
                            schema.preview = None;
                            schema.preview_text = None;
                            window.focus(&schema.field(Field::Name).focus_handle(cx), cx);
                        }
                        view.write_error.clear();
                        cx.notify();
                    }),
                )))
            })
            .child(button(
                "cancel-schema",
                "Cancel",
                None,
                Button::Text,
                self.writing,
                p,
                cx.listener(|view, _, window, cx| view.close_editor(window, cx)),
            ))
            .child(button(
                "review-schema",
                submit_label,
                None,
                if reviewing && schema.drop {
                    Button::Danger
                } else {
                    Button::Primary
                },
                self.writing || schema.stale || schema.missing(engine, cx),
                p,
                cx.listener(|view, _, window, cx| view.submit_schema(window, cx)),
            ));
        dialog(
            "schema-dialog",
            schema.title.clone(),
            585.,
            body,
            footer,
            self.writing,
            &self.dialog_focus,
            p,
            window.viewport_size(),
            cx.listener(|view, _, window, cx| view.close_editor(window, cx)),
            cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if let Some(schema) = &mut view.schema {
                    if schema.menu.take().is_some() {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                }
                view.close_editor(window, cx);
                cx.stop_propagation();
            }),
        )
    }

    fn render_schema_form(&self, schema: &SchemaDialog, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let engine = self.profile.engine;
        let columns = schema.section == SchemaSection::Columns;
        let field = |key: Field| titled_field(key.label(), schema.field(key));
        let mode = |menu: Menu| schema.menu == Some(menu);
        let kind_options = kinds(engine, schema.section);
        let mut options = kind_options
            .iter()
            .map(|kind| (*kind).to_owned())
            .collect::<Vec<_>>();
        if !kind_options.contains(&schema.kind.as_str()) {
            options.push(schema.kind.clone());
        }
        let kind_picker = titled_field(
            "Type",
            dropdown(
                "schema-kind",
                &schema.kind,
                options,
                mode(Menu::Kind),
                self.writing,
                p,
                cx,
                |view, _, cx| view.toggle_schema_menu(Menu::Kind, cx),
                |view, value, _, cx| {
                    if let Some(schema) = &mut view.schema {
                        schema.kind = value;
                        schema.keys.clear();
                        schema.key = None;
                        schema.menu = None;
                    }
                    cx.notify();
                },
            ),
        );
        let mut panel = div().flex().flex_col().gap(px(9.)).child(
            div()
                .flex()
                .gap(px(8.))
                .child(field(Field::Name))
                .when(!columns, |el| el.child(kind_picker)),
        );
        if columns && !schema.manual {
            let choice = dropdown(
                "schema-type-suggestions",
                "",
                column_types(engine)
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                mode(Menu::DataType),
                self.writing,
                p,
                cx,
                |view, _, cx| view.toggle_schema_menu(Menu::DataType, cx),
                |view, value, _, cx| {
                    if let Some(schema) = &mut view.schema {
                        schema.write(Field::DataType, value, cx);
                        schema.menu = None;
                    }
                    cx.notify();
                },
            );
            panel = panel
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(titled_field(
                            "Data type",
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(schema.field(Field::DataType)),
                                )
                                .child(choice),
                        ))
                        .child(field(Field::Default)),
                )
                .child(check(
                    "allow-null-schema",
                    "Allow NULL",
                    schema.nullable,
                    !schema.allow_required || self.writing,
                    p,
                    cx.listener(|view, _, _, cx| {
                        if let Some(schema) = &mut view.schema {
                            schema.nullable = !schema.nullable;
                        }
                        cx.notify();
                    }),
                ))
                .when(engine != Engine::Sqlite, |el| {
                    el.child(field(Field::Description))
                })
                .when(engine == Engine::Postgres, |el| {
                    el.child(field(Field::Generation))
                })
                .when(
                    engine == Engine::Postgres
                        && schema.column_type.as_deref().is_some_and(|original| {
                            original != schema.value(Field::DataType, cx).trim()
                        }),
                    |el| el.child(field(Field::Conversion)),
                );
        }
        if !columns && !schema.manual {
            if schema.needs_columns() {
                panel = panel.child(self.render_schema_keys(schema, cx));
            }
            panel = panel
                .when(schema.kind == "Foreign key", |el| {
                    el.child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(field(Field::Reference))
                            .child(field(Field::ReferenceColumns)),
                    )
                })
                .when(schema.kind == "Check", |el| {
                    el.child(field(Field::Expression))
                });
        }
        if !columns || schema.raw_column {
            if schema.manual {
                let help = match schema.section {
                    SchemaSection::Columns => "Include the type and column options.".into(),
                    SchemaSection::Indexes => {
                        "Include columns, expressions and index options.".into()
                    }
                    SchemaSection::Constraints => schema.owner.as_ref().map_or_else(
                        || "Enter the constraint clause after its name.".into(),
                        |owner| format!("Inline constraint on {owner}."),
                    ),
                };
                panel = panel
                    .child(titled_field(
                        "SQL definition",
                        div().h(px(84.)).child(schema.field(Field::Sql)),
                    ))
                    .child(div().text_size(px(11.)).text_color(p.muted).child(help));
            } else {
                panel = panel.child(div().self_start().child(button(
                    "edit-sql-definition",
                    "Edit SQL definition",
                    Some("chevron-right"),
                    Button::Text,
                    self.writing,
                    p,
                    cx.listener(|view, _, window, cx| {
                        if let Some(schema) = &mut view.schema {
                            let definition = schema.definition(view.profile.engine, cx);
                            schema.write(Field::Sql, definition, cx);
                            schema.manual = true;
                            schema.menu = None;
                            window.focus(&schema.field(Field::Sql).focus_handle(cx), cx);
                        }
                        cx.notify();
                    }),
                )));
            }
        }
        panel
    }

    fn render_schema_keys(&self, schema: &SchemaDialog, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let available = self
            .design
            .as_ref()
            .map(|design| {
                design
                    .columns
                    .iter()
                    .filter_map(|column| {
                        (!schema.keys.contains(&column.column.name))
                            .then(|| column.column.name.clone())
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let cannot_add = self.writing
            || schema.key.is_none()
            || self.profile.engine == Engine::Bigquery
                && schema.kind == "Vector"
                && !schema.keys.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(6.))
                    .child(titled_field(
                        "Columns",
                        dropdown(
                            "select-schema-column",
                            schema.key.as_deref().unwrap_or("Select a column"),
                            available,
                            schema.menu == Some(Menu::Columns),
                            self.writing,
                            p,
                            cx,
                            |view, _, cx| view.toggle_schema_menu(Menu::Columns, cx),
                            |view, value, _, cx| {
                                if let Some(schema) = &mut view.schema {
                                    schema.key = Some(value);
                                    schema.menu = None;
                                }
                                cx.notify();
                            },
                        ),
                    ))
                    .child(button(
                        "add-key-column",
                        "Add selected column",
                        Some("plus"),
                        Button::Tool,
                        cannot_add,
                        p,
                        cx.listener(|view, _, _, cx| {
                            if let Some(schema) = &mut view.schema {
                                if let Some(key) = schema.key.take() {
                                    schema.keys.push(key);
                                }
                            }
                            cx.notify();
                        }),
                    )),
            )
            .child(div().flex().flex_wrap().gap(px(5.)).children(
                schema.keys.iter().enumerate().map(|(index, key)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(7.))
                        .bg(p.panel)
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border)
                        .child(div().font(mono()).text_size(px(11.)).child(key.clone()))
                        .child(
                            button(
                                ("remove-schema-column", index),
                                format!("Remove {key}"),
                                Some("x"),
                                Button::Tool,
                                self.writing,
                                p,
                                cx.listener(move |view, _, _, cx| {
                                    if let Some(schema) = &mut view.schema {
                                        schema.keys.remove(index);
                                    }
                                    cx.notify();
                                }),
                            )
                            .size(px(23.)),
                        )
                }),
            ))
    }

    fn toggle_schema_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        if let Some(schema) = &mut self.schema {
            schema.menu = (schema.menu != Some(menu)).then_some(menu);
            cx.notify();
        }
    }
}

fn read_only(label: &'static str, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(11.))
        .text_color(p.muted)
        .child(icon("lock", 13., p.muted))
        .child(label)
}

fn shown(text: &str) -> &str {
    if text.is_empty() {
        "—"
    } else {
        text
    }
}

fn structure_cell(width: f32, bordered: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_grow(1.)
        .flex_basis(px(width))
        .min_w(px(width))
        .h_full()
        .items_center()
        .px(px(11.))
        .overflow_hidden()
        .when(bordered, |el| el.border_r_1().border_color(p.border))
}

pub(super) fn dropdown<V: 'static>(
    id: &'static str,
    label: &str,
    options: Vec<String>,
    open: bool,
    disabled: bool,
    p: Palette,
    cx: &mut Context<V>,
    toggle: fn(&mut V, &mut Window, &mut Context<V>),
    select: fn(&mut V, String, &mut Window, &mut Context<V>),
) -> Stateful<Div> {
    let menu_width = (options
        .iter()
        .map(|option| option.chars().count())
        .max()
        .unwrap_or(1) as f32
        * 7.
        + 24.)
        .clamp(138., 350.);
    let label = label.to_owned();
    let glyph_only = label.is_empty();
    let opener = button(
        (id, 0usize),
        if glyph_only {
            "Data types".into()
        } else {
            label
        },
        Some("chevron-down"),
        if glyph_only {
            Button::Tool
        } else {
            Button::Secondary
        },
        disabled || options.is_empty(),
        p,
        cx.listener(move |view, _, window, cx| toggle(view, window, cx)),
    );
    let anchor = ScrollHandle::new();
    div()
        .id(id)
        .relative()
        .min_w_0()
        .track_scroll(&anchor)
        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
            if open && event.keystroke.key == "escape" {
                toggle(view, window, cx);
                cx.stop_propagation();
            }
        }))
        .child(opener.aria_expanded(open))
        .when(open && !options.is_empty(), |el| {
            el.child(
                div()
                    .absolute()
                    .top(px(32.))
                    .left_0()
                    .w(px(menu_width))
                    .h_0()
                    .child(
                        deferred(
                            anchored().snap_to_window().child(
                                div()
                                    .id((id, 1usize))
                                    .role(Role::Menu)
                                    .aria_label("Options")
                                    .w(px(menu_width))
                                    .max_h(px(207.))
                                    .overflow_y_scroll()
                                    .occlude()
                                    .p(px(4.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(p.strong)
                                    .bg(p.raised)
                                    .shadow_md()
                                    .on_mouse_down_out(cx.listener(
                                        move |view, event: &MouseDownEvent, window, cx| {
                                            if !anchor.bounds().contains(&event.position) {
                                                toggle(view, window, cx);
                                            }
                                        },
                                    ))
                                    .children(options.into_iter().enumerate().map(
                                        |(index, value)| {
                                            button(
                                                (id, index),
                                                value.clone(),
                                                None,
                                                Button::Menu,
                                                false,
                                                p,
                                                cx.listener(move |view, _, window, cx| {
                                                    select(view, value.clone(), window, cx)
                                                }),
                                            )
                                        },
                                    )),
                            ),
                        )
                        .priority(6),
                    ),
            )
        })
}
