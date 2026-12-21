mod grid;
mod structure;
mod widgets;

pub use grid::{
    copy_row, export_rows, render_grid, render_grid_actions, render_inspector, render_pager,
    GridActionHandlers, GridHandlers, GridOptions, GridState, InspectorHandlers, PagerHandlers,
};

use std::{rc::Rc, sync::Arc};

use gpui::{prelude::*, *};

use crate::context::workspace::{
    application::Workspace,
    domain::{
        Browse, Column, Design, Engine, Failure, Object, Page, Profile, RowChange, SchemaSection,
    },
    infrastructure::desktop::ExportFormat,
};

use super::{
    query::{SqlEditor, SqlEditorEvent},
    theme::Palette,
};
use grid::{editable_value, SidebarResize};
use structure::SchemaDialog;
use widgets::{
    button, check, dialog, dialog_body, dialog_footer, empty, icon, mono, segment, warning, Button,
};

pub enum TableEvent {
    Query(Object),
    Connect,
    Notice(String),
    Busy,
    WidthChanged {
        panel: &'static str,
        width: Option<f32>,
    },
}

impl EventEmitter<TableEvent> for TablePane {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Data,
    Structure,
}

enum TableContent {
    Rows(Page),
    Design(Design),
}

struct Filter {
    column: String,
    value: Entity<SqlEditor>,
    choose_column: bool,
    _subscription: Subscription,
}

struct EditCell {
    row: usize,
    key: Vec<String>,
    column: Column,
    initial: Option<String>,
    is_null: bool,
    input: Entity<SqlEditor>,
    _subscription: Subscription,
}

struct DeleteRow {
    row: usize,
    key: Vec<String>,
}

pub struct TablePane {
    profile: Profile,
    object: Object,
    service: Arc<Workspace>,
    runtime: tokio::runtime::Handle,
    palette: Palette,
    active: bool,
    online: bool,
    loading: bool,
    writing: bool,
    request: u64,
    mode: Mode,
    options: Browse,
    offsets: Vec<u64>,
    page: Option<Arc<Page>>,
    design: Option<Design>,
    error: Option<Failure>,
    write_error: String,
    grid: GridState,
    filter: Option<Filter>,
    edit: Option<EditCell>,
    deletion: Option<DeleteRow>,
    schema: Option<SchemaDialog>,
    section: SchemaSection,
    structure_selection: Option<String>,
    content_width: Pixels,
    compact: bool,
    details_width: Option<f32>,
    structure_scroll: ScrollHandle,
    details_resize: Rc<SidebarResize>,
    dialog_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
}

impl TablePane {
    pub fn new(
        profile: Profile,
        object: Object,
        service: Arc<Workspace>,
        runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            profile,
            object,
            service,
            runtime,
            palette: Palette::new(false),
            active: false,
            online: false,
            loading: false,
            writing: false,
            request: 0,
            mode: Mode::Data,
            options: Browse::default(),
            offsets: Vec::new(),
            page: None,
            design: None,
            error: None,
            write_error: String::new(),
            grid: GridState::new(cx),
            filter: None,
            edit: None,
            deletion: None,
            schema: None,
            section: SchemaSection::Columns,
            structure_selection: None,
            content_width: px(1000.),
            compact: false,
            details_width: None,
            structure_scroll: ScrollHandle::new(),
            details_resize: Rc::default(),
            dialog_focus: cx.focus_handle(),
            restore_focus: None,
        }
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        if self.palette.dark == palette.dark {
            return;
        }
        self.palette = palette;
        if let Some(filter) = &self.filter {
            filter
                .value
                .update(cx, |input, cx| input.set_palette(palette, cx));
        }
        if let Some(edit) = &self.edit {
            edit.input
                .update(cx, |input, cx| input.set_palette(palette, cx));
        }
        if let Some(schema) = &self.schema {
            schema.set_palette(palette, cx);
        }
        cx.notify();
    }

    pub fn set_content_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.content_width != width {
            self.content_width = width;
            cx.notify();
        }
    }

    pub fn set_panel_width(&mut self, panel: &str, width: Option<f32>, cx: &mut Context<Self>) {
        let width = width.filter(|value| value.is_finite() && *value >= 0.);
        let current = match panel {
            "inspector" => &mut self.grid.inspector_width,
            "schema-details" => &mut self.details_width,
            _ => return,
        };
        if *current != width {
            *current = width;
            cx.notify();
        }
    }

    pub fn set_status(&mut self, active: bool, online: bool, cx: &mut Context<Self>) {
        if self.active == active && self.online == online {
            return;
        }
        let was_online = self.online;
        self.active = active;
        self.online = online;
        if !online || !active {
            self.request = self.request.wrapping_add(1);
            self.loading = false;
        }
        if !online && was_online {
            self.page = None;
            self.design = None;
            self.grid.reset();
            self.edit = None;
            self.deletion = None;
            self.schema = None;
            self.restore_focus = None;
            cx.emit(TableEvent::Busy);
        } else if active && online && !self.controls_locked() {
            self.load(cx);
        }
        cx.notify();
    }

    pub fn is_busy(&self) -> bool {
        self.writing
    }

    pub fn has_dialog(&self) -> bool {
        self.deletion.is_some() || self.schema.is_some()
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.writing {
            return true;
        }
        if self.grid.export_open {
            self.grid.export_open = false;
        } else if self.schema.as_mut().is_some_and(SchemaDialog::close_menu) {
            // Escape dismisses the active menu first.
        } else if self.has_dialog() || self.edit.is_some() {
            self.close_editor(window, cx);
        } else if let Some(filter) = self.filter.as_mut() {
            if filter.choose_column {
                filter.choose_column = false;
            } else {
                self.filter = None;
            }
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn controls_locked(&self) -> bool {
        self.writing || self.edit.is_some() || self.has_dialog()
    }

    fn production(&self) -> bool {
        self.profile.environment == "production"
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if !self.active || !self.online {
            return;
        }
        self.request = self.request.wrapping_add(1);
        let request = self.request;
        self.loading = true;
        self.error = None;
        self.grid.selected = None;
        let service = Arc::clone(&self.service);
        let id = self.profile.id.clone();
        let object = self.object.clone();
        let mode = self.mode;
        let options = Browse {
            offset: self.options.offset,
            sort: self.options.sort.clone(),
            descending: self.options.descending,
            filter_column: self.options.filter_column.clone(),
            filter_value: self.options.filter_value.clone(),
        };
        let job = self.runtime.spawn(async move {
            match mode {
                Mode::Data => service
                    .browse(&id, &object, options)
                    .await
                    .map(TableContent::Rows),
                Mode::Structure => service.design(&id, &object).await.map(TableContent::Design),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = finish_job(job).await;
            let _ = this.update(cx, |view, cx| {
                if view.request != request {
                    return;
                }
                view.loading = false;
                match result {
                    Ok(TableContent::Rows(page)) => view.page = Some(Arc::new(page)),
                    Ok(TableContent::Design(design)) => view.design = Some(design),
                    Err(error) => view.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn switch_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.controls_locked() || self.mode == mode {
            return;
        }
        self.mode = mode;
        self.grid.export_open = false;
        if mode == Mode::Data {
            self.structure_selection = None;
            self.section = SchemaSection::Columns;
        }
        self.load(cx);
        cx.notify();
    }

    fn choose_row(&mut self, row: usize, _: &mut Window, cx: &mut Context<Self>) {
        if !self.controls_locked() {
            self.grid.select(row);
            cx.notify();
        }
    }

    fn sort(&mut self, column: String, _: &mut Window, cx: &mut Context<Self>) {
        if self.controls_locked() || self.profile.engine == Engine::Bigquery {
            return;
        }
        self.options.descending =
            self.options.sort.as_ref() == Some(&column) && !self.options.descending;
        self.options.sort = Some(column);
        self.options.offset = 0;
        self.offsets.clear();
        self.reload_page(cx);
    }

    fn reload_page(&mut self, cx: &mut Context<Self>) {
        self.page = None;
        self.grid.reset();
        self.load(cx);
    }

    fn previous_page(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.controls_locked() || self.options.offset == 0 {
            return;
        }
        self.options.offset = self.offsets.pop().unwrap_or(0);
        self.reload_page(cx);
    }

    fn next_page(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.controls_locked() {
            return;
        }
        let Some(page) = self.page.as_ref().filter(|page| page.has_more) else {
            return;
        };
        self.offsets.push(self.options.offset);
        self.options.offset += page.rows.len() as u64;
        self.reload_page(cx);
    }

    fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls_locked() {
            return;
        }
        if self.filter.take().is_some() {
            cx.notify();
            return;
        }
        let Some(page) = &self.page else {
            return;
        };
        let Some(first) = page.columns.first() else {
            return;
        };
        let column = self
            .options
            .filter_column
            .clone()
            .unwrap_or_else(|| first.name.clone());
        let initial = self.options.filter_value.clone().unwrap_or_default();
        let palette = self.palette;
        let value = cx.new(|cx| {
            let mut field = SqlEditor::field(initial, "Contains…", false, cx);
            field.set_label("Contains", cx);
            field.set_palette(palette, cx);
            field
        });
        let subscription = cx.subscribe_in(&value, window, |view, _, event, _, cx| {
            if matches!(event, SqlEditorEvent::Submit) {
                view.apply_filter(false, cx);
            }
        });
        window.focus(&value.focus_handle(cx), cx);
        self.filter = Some(Filter {
            column,
            value,
            choose_column: false,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn apply_filter(&mut self, remove: bool, cx: &mut Context<Self>) {
        if self.controls_locked() {
            return;
        }
        let Some(filter) = self.filter.take() else {
            return;
        };
        let value = filter.value.read(cx).text().to_string();
        let applied = !remove && !value.is_empty();
        self.options.filter_column = applied.then_some(filter.column);
        self.options.filter_value = applied.then_some(value);
        self.options.offset = 0;
        self.offsets.clear();
        self.reload_page(cx);
    }

    fn begin_edit_selected(&mut self, column: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.grid.selected {
            self.begin_edit(row, column, window, cx);
        }
    }

    fn begin_edit(
        &mut self,
        row: usize,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controls_locked()
            || self.loading
            || self.error.is_some()
            || !self.online
            || !self.active
        {
            return;
        }
        let Some(page) = &self.page else {
            return;
        };
        let Some(value) = editable_value(page, row, &name).cloned() else {
            return;
        };
        let Some(column) = page
            .columns
            .iter()
            .find(|column| column.name == name)
            .cloned()
        else {
            return;
        };
        let Some(key) = page
            .row_writes
            .as_ref()
            .and_then(|writes| writes.keys.get(row))
            .cloned()
            .flatten()
        else {
            return;
        };
        let palette = self.palette;
        let production = self.production();
        let is_null = value.is_none();
        let input = cx.new(|cx| {
            let mut input = SqlEditor::text_area(value.clone().unwrap_or_default(), "NULL", cx);
            input.set_label(format!("Edit {}", column.name), cx);
            input.set_palette(palette, cx);
            input.set_editable(!is_null, cx);
            input.set_submit_on_enter(!production, cx);
            input
        });
        let subscription =
            cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
                SqlEditorEvent::Submit if !view.production() => view.save_cell(window, cx),
                SqlEditorEvent::Changed(_) => cx.notify(),
                _ => {}
            });
        self.restore_focus = window.focused(cx);
        window.focus(&input.focus_handle(cx), cx);
        self.grid.selected = Some(row);
        self.filter = None;
        self.write_error.clear();
        self.edit = Some(EditCell {
            row,
            key,
            column,
            initial: value,
            is_null,
            input,
            _subscription: subscription,
        });
        cx.emit(TableEvent::Busy);
        cx.notify();
    }

    fn begin_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls_locked() || self.loading || self.error.is_some() || !self.online {
            return;
        }
        let Some(row) = self.grid.selected else {
            return;
        };
        let Some(key) = self.selected_key().cloned() else {
            return;
        };
        self.deletion = Some(DeleteRow { row, key });
        self.write_error.clear();
        self.restore_focus = window.focused(cx);
        window.focus(&self.dialog_focus, cx);
        cx.emit(TableEvent::Busy);
        cx.notify();
    }

    fn selected_key(&self) -> Option<&Vec<String>> {
        let row = self.grid.selected?;
        self.page
            .as_ref()?
            .row_writes
            .as_ref()?
            .keys
            .get(row)?
            .as_ref()
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.edit = None;
        self.deletion = None;
        self.schema = None;
        self.write_error.clear();
        if let Some(focus) = self.restore_focus.take() {
            window.focus(&focus, cx);
        } else if self.mode == Mode::Data && self.page.is_some() {
            self.grid.focus(window, cx);
        }
        cx.emit(TableEvent::Busy);
        cx.notify();
    }

    fn save_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else {
            return;
        };
        let value = (!edit.is_null).then(|| edit.input.read(cx).text().to_string());
        if value == edit.initial {
            return;
        }
        self.write_row(
            edit.key.clone(),
            RowChange::Update {
                column: edit.column.name.clone(),
                value,
            },
            window,
            cx,
        );
    }

    fn write_row(
        &mut self,
        key: Vec<String>,
        change: RowChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.writing || self.loading || !self.active || !self.online {
            return;
        }
        self.write_error.clear();
        self.writing = true;
        cx.emit(TableEvent::Busy);
        if let Some(edit) = &self.edit {
            edit.input
                .update(cx, |input, cx| input.set_editable(false, cx));
        }
        let deleting = matches!(&change, RowChange::Delete);
        let service = Arc::clone(&self.service);
        let object = self.object.clone();
        let id = self.profile.id.clone();
        let job = self
            .runtime
            .spawn(async move { service.mutate_row(&id, &object, &key, &change, true).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = finish_job(job).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.writing = false;
                match result {
                    Ok(()) => {
                        view.close_editor(window, cx);
                        if deleting
                            && view.options.offset > 0
                            && view.page.as_ref().is_some_and(|page| page.rows.len() == 1)
                        {
                            view.options.offset = view.offsets.pop().unwrap_or(0);
                        }
                        view.reload_page(cx);
                        cx.emit(TableEvent::Notice(if deleting {
                            "Row deleted.".into()
                        } else {
                            "Cell saved.".into()
                        }));
                    }
                    Err(error) => {
                        view.write_error = error.message;
                        if let Some(edit) = &view.edit {
                            edit.input
                                .update(cx, |input, cx| input.set_editable(!edit.is_null, cx));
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

    fn toggle_inspector(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.grid.inspector = !self.grid.inspector;
        cx.notify();
    }

    fn hide_inspector(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.grid.inspector = false;
        cx.notify();
    }

    fn resize_inspector(&mut self, width: Option<f32>, _: &mut Window, cx: &mut Context<Self>) {
        self.set_panel_width("inspector", width, cx);
        cx.emit(TableEvent::WidthChanged {
            panel: "inspector",
            width,
        });
    }

    fn copy_selected_row(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(row), Some(page)) = (self.grid.selected, &self.page) {
            if copy_row(page, row, cx) {
                cx.emit(TableEvent::Notice("Row copied.".into()));
            }
        }
    }

    fn copy_cell(&mut self, text: String, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(TableEvent::Notice("Value copied.".into()));
    }

    fn toggle_export(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.grid.export_open = !self.grid.export_open;
        cx.notify();
    }

    fn export(&mut self, format: ExportFormat, _: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page.as_ref().filter(|_| !self.grid.export_busy) else {
            return;
        };
        self.grid.export_open = false;
        self.grid.export_busy = true;
        let job = export_rows(page, &self.object.name, format, &self.runtime, cx);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                view.grid.export_busy = false;
                match result {
                    Ok(true) => cx.emit(TableEvent::Notice(match format {
                        ExportFormat::Csv => "Exported to CSV.".into(),
                        ExportFormat::Json => "Exported to JSON.".into(),
                    })),
                    Ok(false) => {}
                    Err(error) => cx.emit(TableEvent::Notice(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn query(&self, cx: &mut Context<Self>) {
        cx.emit(TableEvent::Query(self.object.clone()));
    }

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let profile = &self.profile;
        let object = &self.object;
        let mut path = vec![
            profile.name.clone(),
            if profile.engine == Engine::Bigquery {
                profile.project.clone()
            } else if profile.database.is_empty() {
                object.namespace.clone()
            } else {
                profile.database.clone()
            },
        ];
        if profile.engine == Engine::Bigquery
            || !profile.database.is_empty() && profile.database != object.namespace
        {
            path.push(object.namespace.clone());
        }
        path.extend(object.location.clone());
        let object_type = if object.kind.contains("view") {
            "View"
        } else {
            "Table"
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .px(px(21.))
            .pt(px(16.))
            .pb(px(17.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(6.))
                    .mb(px(13.))
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(icon("database", 14., p.muted))
                    .children(path.into_iter().enumerate().map(|(index, part)| {
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap(px(6.))
                            .when(index > 0, |el| {
                                el.child(icon("chevron-right", 13., p.muted))
                            })
                            .child(div().min_w_0().text_ellipsis().child(part))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .size(px(43.))
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(11.))
                                    .border_1()
                                    .border_color(p.strong)
                                    .bg(p.selected)
                                    .child(icon("table-2", 22., p.accent_text)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(27.))
                                            .line_height(px(29.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_ellipsis()
                                            .child(object.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .mt(px(4.))
                                            .text_size(px(11.))
                                            .text_color(p.muted)
                                            .child(format!(
                                                "{object_type}  ·  {}  ·  {}",
                                                engine_name(profile.engine),
                                                environment_name(&profile.environment)
                                            )),
                                    ),
                            ),
                    )
                    .child(button(
                        "table-query",
                        "Query",
                        Some("square-terminal"),
                        Button::Standard,
                        self.has_dialog() || self.writing,
                        p,
                        cx.listener(|view, _, _, cx| view.query(cx)),
                    )),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let locked = self.controls_locked();
        let data = self.mode == Mode::Data;
        let can_filter = !locked
            && self.online
            && self
                .page
                .as_ref()
                .is_some_and(|page| !page.columns.is_empty());
        let filter = self.options.filter_value.is_some();
        let can_delete =
            !locked && !self.loading && self.error.is_none() && self.selected_key().is_some();
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap(px(if self.compact { 4. } else { 7. }))
            .min_h(px(46.))
            .px(px(13.))
            .py(px(5.))
            .border_y_1()
            .border_color(p.border)
            .bg(p.deep)
            .child(
                segment(p)
                    .child(button(
                        "show-data",
                        "Data",
                        Some("table-2"),
                        Button::Segment(data),
                        locked,
                        p,
                        cx.listener(|view, _, _, cx| view.switch_mode(Mode::Data, cx)),
                    ))
                    .child(button(
                        "show-structure",
                        "Structure",
                        Some("columns-3"),
                        Button::Segment(!data),
                        locked,
                        p,
                        cx.listener(|view, _, _, cx| view.switch_mode(Mode::Structure, cx)),
                    )),
            )
            .child(div().flex_1())
            .when(data && self.profile.engine != Engine::Bigquery, |el| {
                el.child(
                    button(
                        "filter-table",
                        if filter { "Filter  1" } else { "Filter" },
                        Some("list-filter"),
                        Button::Secondary,
                        !can_filter,
                        p,
                        cx.listener(|view, _, window, cx| view.toggle_filter(window, cx)),
                    )
                    .when(filter, |el| el.text_color(p.accent_text)),
                )
            })
            .child(button(
                "refresh-table",
                "Refresh table",
                Some("refresh-cw"),
                Button::Tool,
                locked || !self.online || self.loading,
                p,
                cx.listener(|view, _, _, cx| view.load(cx)),
            ))
            .when(
                data && self.online
                    && self
                        .page
                        .as_ref()
                        .is_some_and(|page| page.row_writes.is_some()),
                |el| {
                    el.child(button(
                        "delete-row",
                        "Delete row",
                        Some("trash-2"),
                        Button::Secondary,
                        !can_delete,
                        p,
                        cx.listener(|view, _, window, cx| view.begin_delete(window, cx)),
                    ))
                },
            )
            .when(data && self.online, |el| {
                el.child(render_grid_actions(
                    self.page.as_deref().filter(|_| self.error.is_none()),
                    &self.grid,
                    p,
                    GridActionHandlers {
                        toggle_inspector: Self::toggle_inspector,
                        copy: Self::copy_selected_row,
                        toggle_export: Self::toggle_export,
                        export: Self::export,
                    },
                    cx,
                ))
            })
    }

    fn render_filter(&self, filter: &Filter, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let columns = self
            .page
            .as_ref()
            .map(|page| {
                page.columns
                    .iter()
                    .map(|column| column.name.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(13.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.border)
            .bg(p.panel)
            .child(icon("list-filter", 16., p.muted))
            .child(structure::dropdown(
                "filter-column",
                &filter.column,
                columns,
                filter.choose_column,
                false,
                p,
                cx,
                |view, _, cx| {
                    if let Some(filter) = view.filter.as_mut() {
                        filter.choose_column = !filter.choose_column;
                    }
                    cx.notify();
                },
                |view, name, _, cx| {
                    if let Some(filter) = view.filter.as_mut() {
                        filter.column = name;
                        filter.choose_column = false;
                    }
                    cx.notify();
                },
            ))
            .child(div().w(px(230.)).child(filter.value.clone()))
            .child(button(
                "apply-filter",
                "Apply",
                None,
                Button::Secondary,
                false,
                p,
                cx.listener(|view, _, _, cx| view.apply_filter(false, cx)),
            ))
            .when(self.options.filter_value.is_some(), |el| {
                el.child(button(
                    "remove-filter",
                    "Remove filter",
                    None,
                    Button::Text,
                    false,
                    p,
                    cx.listener(|view, _, _, cx| view.apply_filter(true, cx)),
                ))
            })
            .child(div().flex_1())
            .child(button(
                "close-filter",
                "Close filters",
                Some("x"),
                Button::Tool,
                false,
                p,
                cx.listener(|view, _, window, cx| view.toggle_filter(window, cx)),
            ))
    }

    fn render_edit_cell(&self, edit: &EditCell, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let editing_value = (!edit.is_null).then(|| edit.input.read(cx).text().to_string());
        let disabled = self.writing || edit.initial == editing_value;
        div()
            .id("edit-cell")
            .flex()
            .flex_wrap()
            .flex_none()
            .items_end()
            .gap(px(8.))
            .px(px(13.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.border)
            .bg(p.panel)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    view.close_editor(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .min_w(px(230.))
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .items_center()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(edit.column.name.clone()),
                            )
                            .child(
                                div()
                                    .font(mono())
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child(format!(
                                        "{} · Row {}",
                                        edit.column.data_type,
                                        self.options.offset + edit.row as u64 + 1,
                                    )),
                            ),
                    )
                    .child(div().h(px(48.)).child(edit.input.clone())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(edit.column.nullable, |el| {
                        el.child(check(
                            "set-cell-null",
                            "Set NULL",
                            edit.is_null,
                            self.writing,
                            p,
                            cx.listener(|view, _, window, cx| {
                                if let Some(edit) = view.edit.as_mut() {
                                    edit.is_null = !edit.is_null;
                                    edit.input.update(cx, |input, cx| {
                                        input.set_editable(!edit.is_null, cx)
                                    });
                                    if !edit.is_null {
                                        window.focus(&edit.input.focus_handle(cx), cx);
                                    }
                                }
                                cx.notify();
                            }),
                        ))
                    })
                    .child(button(
                        "cancel-edit",
                        "Cancel",
                        None,
                        Button::Text,
                        self.writing,
                        p,
                        cx.listener(|view, _, window, cx| view.close_editor(window, cx)),
                    ))
                    .child(button(
                        "save-cell",
                        if self.writing {
                            "Saving…"
                        } else if self.production() {
                            "Save in production"
                        } else {
                            "Save cell"
                        },
                        None,
                        Button::Primary,
                        disabled,
                        p,
                        cx.listener(|view, _, window, cx| view.save_cell(window, cx)),
                    )),
            )
            .when(!self.write_error.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .child(warning(self.write_error.clone(), p, true)),
                )
            })
    }

    fn render_data(&self, page: &Arc<Page>, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let options = GridOptions {
            sorted: self.options.sort.as_deref(),
            descending: self.options.descending,
            sort_disabled: self.controls_locked(),
            editing: self
                .edit
                .as_ref()
                .map(|edit| (edit.row, edit.column.name.as_str())),
        };
        let can_edit = !self.controls_locked() && !self.loading;
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(render_grid(
                page,
                self.options.offset,
                &self.grid,
                p,
                options,
                GridHandlers {
                    select: Self::choose_row,
                    sort: (self.profile.engine != Engine::Bigquery).then_some(Self::sort),
                    edit: can_edit.then_some(Self::begin_edit),
                },
                cx,
            ))
            .when(self.grid.inspector, |el| {
                el.child(render_inspector(
                    page,
                    self.options.offset,
                    &self.grid,
                    self.content_width,
                    p,
                    InspectorHandlers {
                        close: Self::hide_inspector,
                        copy: Self::copy_cell,
                        edit: can_edit.then_some(Self::begin_edit_selected),
                        can_edit: Some(|page, row, column| {
                            editable_value(page, row, column).is_some()
                        }),
                        resize: Some(Self::resize_inspector),
                    },
                    cx,
                ))
            })
    }

    fn render_content(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        if !self.online {
            return empty(
                "database",
                "Connection closed",
                Some("Reconnect to refresh this table.".into()),
                p,
            )
            .child(div().mt(px(9.)).child(button(
                "connect-table",
                "Connect",
                None,
                Button::Primary,
                false,
                p,
                cx.listener(|_, _, _, cx| cx.emit(TableEvent::Connect)),
            )));
        }
        let missing = match self.mode {
            Mode::Data => self.page.is_none(),
            Mode::Structure => self.design.is_none(),
        };
        if self.loading && missing {
            return div()
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(p.muted)
                .child(icon("loader-circle", 16., p.muted))
                .child(if self.mode == Mode::Data {
                    "Loading rows…"
                } else {
                    "Loading structure…"
                });
        }
        if let Some(error) = &self.error {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .p(px(13.))
                .child(warning(error.message.clone(), p, true))
                .when(error.code == "previewUnavailable", |el| {
                    el.child(button(
                        "open-error-query",
                        "Open query",
                        Some("square-terminal"),
                        Button::Secondary,
                        false,
                        p,
                        cx.listener(|view, _, _, cx| view.query(cx)),
                    ))
                });
        }
        match self.mode {
            Mode::Data => self
                .page
                .as_ref()
                .map_or_else(|| div().flex_1(), |page| self.render_data(page, cx)),
            Mode::Structure => self.design.as_ref().map_or_else(
                || div().flex_1(),
                |design| self.render_structure(design, cx),
            ),
        }
    }

    fn render_delete(
        &self,
        deletion: &DeleteRow,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Deferred {
        let p = self.palette;
        dialog(
            "delete-row-dialog",
            format!(
                "Delete row {}?",
                self.options.offset + deletion.row as u64 + 1
            ),
            475.,
            dialog_body()
                .child(div().text_color(p.secondary).child(format!(
                    "This will permanently delete the selected row from {}.{}.",
                    self.object.namespace, self.object.name,
                )))
                .child(div().text_color(p.secondary).child(format!(
                    "{} · {}",
                    self.profile.name,
                    environment_name(&self.profile.environment)
                )))
                .when(!self.write_error.is_empty(), |el| {
                    el.child(warning(self.write_error.clone(), p, true))
                }),
            dialog_footer(p)
                .child(button(
                    "cancel-delete-row",
                    "Cancel",
                    None,
                    Button::Text,
                    self.writing,
                    p,
                    cx.listener(|view, _, window, cx| view.close_editor(window, cx)),
                ))
                .child(button(
                    "confirm-delete-row",
                    if self.writing {
                        "Deleting…"
                    } else {
                        "Delete row"
                    },
                    None,
                    Button::Danger,
                    self.writing,
                    p,
                    cx.listener(|view, _, window, cx| {
                        if let Some(deletion) = &view.deletion {
                            view.write_row(deletion.key.clone(), RowChange::Delete, window, cx);
                        }
                    }),
                )),
            self.writing,
            &self.dialog_focus,
            p,
            window.viewport_size(),
            cx.listener(|view, _, window, cx| view.close_editor(window, cx)),
            cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    view.close_editor(window, cx);
                    cx.stop_propagation();
                }
            }),
        )
    }
}

impl Render for TablePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.compact = window.viewport_size().width <= px(950.);
        let p = self.palette;
        div()
            .id("table-pane")
            .role(Role::TabPanel)
            .aria_label(self.object.name.clone())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(p.surface)
            .text_color(p.text)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && view.dismiss(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(self.render_header(cx))
            .child(self.render_toolbar(cx))
            .children(
                self.filter
                    .as_ref()
                    .filter(|_| self.mode == Mode::Data && self.online)
                    .map(|filter| self.render_filter(filter, cx)),
            )
            .children(
                self.edit
                    .as_ref()
                    .filter(|_| self.online)
                    .map(|edit| self.render_edit_cell(edit, cx)),
            )
            .child(self.render_content(cx))
            .when(
                self.mode == Mode::Data && self.online && self.error.is_none(),
                |el| {
                    el.child(render_pager(
                        self.page.as_deref(),
                        self.options.offset,
                        self.loading || self.controls_locked(),
                        None,
                        p,
                        PagerHandlers {
                            previous: Self::previous_page,
                            next: Self::next_page,
                        },
                        cx,
                    ))
                },
            )
            .children(
                self.deletion
                    .as_ref()
                    .filter(|_| self.active && self.online)
                    .map(|deletion| self.render_delete(deletion, window, cx)),
            )
            .children(
                self.schema
                    .as_ref()
                    .filter(|_| self.active && self.online)
                    .map(|schema| self.render_schema_dialog(schema, window, cx)),
            )
    }
}

async fn finish_job<T>(task: tokio::task::JoinHandle<Result<T, Failure>>) -> Result<T, Failure> {
    task.await
        .map_err(|error| Failure::new("operation", error.to_string()))?
}

fn engine_name(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "PostgreSQL",
        Engine::Mysql => "MySQL",
        Engine::Bigquery => "BigQuery",
        Engine::Sqlite => "SQLite",
    }
}

fn environment_name(environment: &str) -> &str {
    match environment {
        "local" => "Local",
        "development" => "Development",
        "staging" => "Staging",
        "production" => "Production",
        other => other,
    }
}
