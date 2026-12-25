use std::sync::Arc;

use gpui::{prelude::*, *};

use crate::context::workspace::{
    domain::{Engine, Estimate, Object, PAGE_SIZE, Page, Profile},
    infrastructure::desktop::ExportFormat,
};

use super::{
    CatalogEntry, Connection, Dialog, QueryRecord, Rowlark, Tab, Uuid, engine_name,
    query::{
        QueryCallbacks, QueryHeader, QueryStage, SqlCatalog, SqlDialect, SqlEditor, SqlEditorEvent,
        SqlTable, query_header,
    },
    tables::{
        GridActionHandlers, GridHandlers, GridOptions, GridState, InspectorHandlers, PagerHandlers,
        copy_row, export_rows, render_grid, render_grid_actions, render_inspector, render_pager,
    },
    theme::{Palette, button, empty, icon, notice},
    title_case,
};

pub(super) struct Confirmation {
    sql: String,
    location: Option<String>,
    estimate: Option<Estimate>,
}

pub(super) struct QueryView {
    _subscriptions: Vec<Subscription>,
    pub connection: String,
    editor: Entity<SqlEditor>,
    location: Option<Entity<SqlEditor>>,
    stage: QueryStage,
    results: Option<Arc<Page>>,
    page: Option<Arc<Page>>,
    offset: usize,
    error: Option<String>,
    outcome: Option<String>,
    grid: GridState,
    pub confirmation: Option<Confirmation>,
    editor_height: Option<Pixels>,
    editor_drag: Option<(Pixels, Pixels)>,
}

impl QueryView {
    pub fn dismiss_export(&mut self) {
        self.grid.export_open = false;
    }
    pub fn busy(&self) -> bool {
        self.stage != QueryStage::Idle || self.grid.export_busy
    }

    pub fn set_palette(&mut self, p: Palette, cx: &mut App) {
        self.editor
            .update(cx, |editor, cx| editor.set_palette(p, cx));
        if let Some(location) = &self.location {
            location.update(cx, |editor, cx| editor.set_palette(p, cx));
        }
    }

    fn set_stage(&mut self, stage: QueryStage, cx: &mut App) {
        self.stage = stage;
        if let Some(location) = &self.location {
            location.update(cx, |editor, cx| {
                editor.set_editable(stage == QueryStage::Idle, cx)
            });
        }
    }

    fn page_by(&mut self, direction: isize) {
        let Some(results) = &self.results else { return };
        let offset = self
            .offset
            .saturating_add_signed(direction * PAGE_SIZE as isize);
        if offset >= results.rows.len() && offset > 0 {
            return;
        }
        self.offset = offset;
        let end = (offset + PAGE_SIZE).min(results.rows.len());
        self.page = Some(Arc::new(Page {
            columns: results.columns.clone(),
            rows: results.rows[offset..end].to_vec(),
            has_more: end < results.rows.len(),
            total: results.total,
            affected: results.affected,
            elapsed_ms: results.elapsed_ms,
            bytes_processed: results.bytes_processed.clone(),
            bytes_billed: results.bytes_billed.clone(),
            job_id: results.job_id.clone(),
            ..Page::default()
        }));
        self.grid.reset();
    }
}

fn dialect(engine: Engine) -> SqlDialect {
    match engine {
        Engine::Postgres => SqlDialect::Postgres,
        Engine::Mysql => SqlDialect::Mysql,
        Engine::Bigquery => SqlDialect::BigQuery,
        Engine::Sqlite => SqlDialect::Sqlite,
    }
}

pub(super) fn object_sql(profile: &Profile, object: &Object) -> String {
    if profile.engine == Engine::Bigquery {
        let name =
            format!("{}.{}.{}", profile.project, object.namespace, object.name).replace('`', "\\`");
        format!("SELECT *\nFROM `{name}`\nLIMIT 100;")
    } else {
        let delimiter = if profile.engine == Engine::Mysql {
            '`'
        } else {
            '"'
        };
        let quote = |name: &str| {
            format!(
                "{delimiter}{}{delimiter}",
                name.replace(delimiter, &format!("{delimiter}{delimiter}"))
            )
        };
        format!(
            "SELECT *\nFROM {}.{}\nLIMIT 100;",
            quote(&object.namespace),
            quote(&object.name)
        )
    }
}

impl Rowlark {
    fn build_catalog(&self, id: &str) -> SqlCatalog {
        let namespaces = match self.connections.get(id) {
            Some(Connection::Online(namespaces)) => {
                namespaces.iter().map(|ns| ns.name.clone()).collect()
            }
            _ => Vec::new(),
        };
        let tables = self
            .catalog
            .iter()
            .filter_map(|((connection, namespace), entry)| {
                if connection != id {
                    return None;
                }
                let CatalogEntry::Ready(objects) = entry else {
                    return None;
                };
                Some((
                    namespace.clone(),
                    objects
                        .iter()
                        .map(|object| SqlTable {
                            name: object.name.clone(),
                            kind: object.kind.clone(),
                            columns: self
                                .columns
                                .get(&(id.to_owned(), namespace.clone(), object.name.clone()))
                                .cloned()
                                .flatten(),
                        })
                        .collect(),
                ))
            })
            .collect();
        SqlCatalog {
            project: self
                .profile(id)
                .map(|p| p.project.clone())
                .unwrap_or_default(),
            namespaces,
            tables,
        }
    }

    pub(super) fn refresh_query_catalog(&mut self, id: &str, cx: &mut Context<Self>) {
        let catalog = self.build_catalog(id);
        for view in self
            .query_views
            .values()
            .filter(|view| view.connection == id)
        {
            view.editor
                .update(cx, |editor, cx| editor.set_catalog(catalog.clone(), cx));
        }
    }

    fn load_columns(&mut self, id: &str, namespace: &str, name: &str, cx: &mut Context<Self>) {
        let Some(CatalogEntry::Ready(objects)) = self.catalog.get(&(id.into(), namespace.into()))
        else {
            return;
        };
        let Some(object) = objects.iter().find(|object| object.name == name).cloned() else {
            return;
        };
        let key = (id.to_owned(), namespace.to_owned(), name.to_owned());
        if self.columns.contains_key(&key) {
            return;
        }
        self.columns.insert(key.clone(), None);
        let generation = self.connection_generation.get(id).copied();
        let workspace = self.desktop.workspace.clone();
        let connection = id.to_owned();
        let task = self
            .runtime
            .spawn(async move { workspace.design(&connection, &object).await });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                if this.connection_generation.get(&key.0).copied() != generation
                    || !this.online(&key.0)
                {
                    return;
                }
                if let Ok(Ok(design)) = result {
                    let names = design
                        .columns
                        .iter()
                        .map(|column| column.column.name.clone())
                        .collect();
                    this.columns.insert(key.clone(), Some(names));
                    this.refresh_query_catalog(&key.0, cx);
                } else {
                    this.columns.remove(&key);
                }
            });
        })
        .detach();
    }

    pub(super) fn query_body(
        &mut self,
        tab: Tab,
        profile: Profile,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Tab::Query {
            id, sql, location, ..
        } = tab
        else {
            unreachable!()
        };
        let p = self.palette;
        let engine = dialect(profile.engine);
        if !self.query_views.contains_key(&id) {
            let catalog = self.build_catalog(&profile.id);
            let editor = cx.new(|cx| {
                let mut editor = SqlEditor::new(sql, engine, cx);
                editor.set_palette(p, cx);
                editor.set_catalog(catalog, cx);
                editor
            });
            let mut subscriptions = Vec::new();
            let tab_id = id.clone();
            let connection = profile.id.clone();
            subscriptions.push(cx.subscribe_in(
                &editor,
                window,
                move |this, _, event, window, cx| {
                    match event {
                        SqlEditorEvent::Changed(sql) => {
                            if let Some(Tab::Query { sql: current, .. }) =
                                this.prefs.tabs.iter_mut().find(|tab| tab.id() == tab_id)
                            {
                                current.clone_from(sql);
                                this.persist(cx);
                                cx.notify();
                            }
                        }
                        SqlEditorEvent::Run if this.prefs.active == tab_id => {
                            this.prepare_query(window, cx)
                        }
                        SqlEditorEvent::LoadNamespace(name) => {
                            if let Some(Connection::Online(namespaces)) =
                                this.connections.get(&connection)
                                && let Some(namespace) = namespaces
                                    .iter()
                                    .find(|namespace| &namespace.name == name)
                                    .cloned()
                            {
                                this.load_namespace(connection.clone(), namespace, cx);
                            }
                        }
                        SqlEditorEvent::LoadColumns { namespace, table } => {
                            this.load_columns(&connection, namespace, table, cx)
                        }
                        _ => {}
                    }
                },
            ));
            let location = if profile.engine == Engine::Bigquery {
                let input = cx.new(|cx| {
                    let mut input = SqlEditor::field(
                        location.unwrap_or_else(|| profile.location.clone()),
                        "Execution location",
                        false,
                        cx,
                    );
                    input.set_palette(p, cx);
                    input
                });
                let tab = id.clone();
                subscriptions.push(cx.subscribe(&input, move |this, _, event, cx| {
                    if let SqlEditorEvent::Changed(value) = event {
                        this.update_location(&tab, value.clone(), cx);
                    }
                }));
                Some(input)
            } else {
                None
            };
            let mut grid = GridState::new(cx);
            grid.inspector_width = self.prefs.sidebar_widths.get("inspector").copied();
            self.query_views.insert(
                id.clone(),
                QueryView {
                    _subscriptions: subscriptions,
                    connection: profile.id.clone(),
                    editor,
                    location,
                    stage: QueryStage::Idle,
                    results: None,
                    page: None,
                    offset: 0,
                    error: None,
                    outcome: None,
                    grid,
                    confirmation: None,
                    editor_height: None,
                    editor_drag: None,
                },
            );
        }

        let view = &self.query_views[&id];
        let viewport = f32::from(window.viewport_size().width);
        let content_width = viewport
            - if self.prefs.explorer {
                self.width(viewport)
            } else {
                0.
            };
        let detail = match profile.engine {
            Engine::Bigquery => format!(
                "{} · {}",
                if profile.billing_project.is_empty() {
                    &profile.project
                } else {
                    &profile.billing_project
                },
                profile.project
            ),
            Engine::Sqlite => format!(
                "SQLite · {}",
                std::path::Path::new(&profile.sqlite_path)
                    .file_name()
                    .and_then(|part| part.to_str())
                    .unwrap_or(&profile.sqlite_path)
            ),
            _ => format!(
                "{} · {}",
                engine_name(profile.engine),
                if profile.database.is_empty() {
                    &profile.host
                } else {
                    &profile.database
                }
            ),
        };
        let header = query_header(
            QueryHeader {
                name: profile.name.clone(),
                detail,
                environment: title_case(&profile.environment),
                production: profile.environment == "production",
                dialect: engine,
                online: self.online(&profile.id),
                has_sql: !view.editor.read(cx).text().trim().is_empty(),
                stage: view.stage,
                location: view.location.clone(),
            },
            QueryCallbacks::<Self> {
                format: |this, _, cx| this.format_query(cx),
                save: |this, window, cx| this.save_query(window, cx),
                run: |this, window, cx| this.prepare_query(window, cx),
                cancel: |this, _, cx| this.cancel_query(cx),
                connect: |this, _, cx| {
                    if let Some(id) = this.active().map(|tab| tab.connection_id().to_owned()) {
                        this.ensure_connection(id, cx);
                    }
                },
            },
            p,
            cx,
        );
        let page = view.page.as_ref();
        let offset = view.offset as u64;
        let results = view.results.as_deref();
        let pane = div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(46.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(13.))
                    .bg(p.deep)
                    .border_y_1()
                    .border_color(p.border)
                    .child(icon("square-terminal", p.accent, 15.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Results"))
                    .children(
                        match view.stage {
                            QueryStage::Idle => None,
                            QueryStage::Estimating => Some("Estimating bytes"),
                            QueryStage::Running => Some("Running"),
                            QueryStage::Cancelling => Some("Cancellation requested"),
                        }
                        .map(|stage| {
                            div()
                                .id("query-stage")
                                .text_size(px(10.))
                                .text_color(p.muted)
                                .role(Role::Status)
                                .child(stage)
                        }),
                    )
                    .child(div().flex_1())
                    .when(viewport > 950., |d| {
                        d.when_some(results, |d, result| {
                            d.when_some(result.bytes_processed.as_ref(), |d, bytes| {
                                d.child(metric(format!("{} processed", byte_label(bytes)), p))
                            })
                            .when_some(result.bytes_billed.as_ref(), |d, bytes| {
                                d.child(metric(format!("{} billed", byte_label(bytes)), p))
                            })
                            .when_some(
                                result.job_id.as_ref(),
                                |d, id| {
                                    d.child(
                                        metric(format!("Job {id}"), p)
                                            .max_w(px(95.))
                                            .text_ellipsis(),
                                    )
                                },
                            )
                        })
                    })
                    .when(page.is_some(), |d| {
                        d.child(render_grid_actions(
                            page.map(AsRef::as_ref),
                            &view.grid,
                            p,
                            GridActionHandlers::<Self> {
                                toggle_inspector: |this, _, cx| {
                                    this.view_change(cx, |view| {
                                        view.grid.inspector = !view.grid.inspector
                                    })
                                },
                                copy: |this, _, cx| this.copy_selected(cx),
                                toggle_export: |this, _, cx| {
                                    this.view_change(cx, |view| {
                                        view.grid.export_open = !view.grid.export_open
                                    })
                                },
                                export: |this, format, _, cx| this.export_query(format, cx),
                            },
                            cx,
                        ))
                    }),
            )
            .when_some(view.error.clone(), |d, error| {
                let location = view
                    .location
                    .as_ref()
                    .map(|editor| editor.read(cx).text().trim().to_owned());
                let locations: std::collections::HashSet<_> =
                    match self.connections.get(&profile.id) {
                        Some(Connection::Online(namespaces)) => namespaces
                            .iter()
                            .filter_map(|ns| ns.location.clone())
                            .collect(),
                        _ => std::collections::HashSet::new(),
                    };
                let suggestion = location
                    .filter(|location| {
                        error == format!("Location {location} does not support this operation.")
                    })
                    .and_then(|current| {
                        (locations.len() == 1)
                            .then(|| locations.into_iter().next())
                            .flatten()
                            .filter(|location| location != &current)
                    });
                d.child(
                    div()
                        .px(px(9.))
                        .py(px(6.))
                        .child(notice(error, p, true))
                        .when_some(suggestion, |d, location| {
                            let tab = id.clone();
                            d.child(
                                button(
                                    "sql-location-suggestion",
                                    format!("Use {location} for this tab"),
                                    p,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(query) = this.query_views.get(&tab)
                                            && let Some(editor) = &query.location
                                        {
                                            editor.update(cx, |editor, cx| {
                                                editor.set_text(location.clone(), cx)
                                            });
                                        }
                                        this.update_location(&tab, location.clone(), cx);
                                    },
                                )),
                            )
                        }),
                )
            })
            .when_some(view.outcome.clone(), |d, outcome| {
                d.child(div().px(px(9.)).py(px(6.)).child(notice(outcome, p, false)))
            })
            .when(view.confirmation.is_some() && self.dialog.is_none(), |d| {
                d.child(
                    button("sql-review", "Review and run", p, true).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.show_dialog(
                                Dialog::ConfirmSql {
                                    tab: this.prefs.active.clone(),
                                },
                                window,
                                cx,
                            );
                        },
                    )),
                )
            })
            .child(
                div()
                    .flex()
                    .min_h_0()
                    .flex_1()
                    .when_some(page, |d, page| {
                        d.child(render_grid(
                            page,
                            offset,
                            &view.grid,
                            p,
                            GridOptions::default(),
                            GridHandlers::<Self> {
                                select: |this, index, _, cx| {
                                    this.view_change(cx, |view| view.grid.select(index))
                                },
                                sort: None,
                                edit: None,
                            },
                            cx,
                        ))
                        .when(view.grid.inspector, |d| {
                            d.child(render_inspector(
                                page,
                                offset,
                                &view.grid,
                                px(content_width),
                                p,
                                InspectorHandlers::<Self> {
                                    close: |this, _, cx| {
                                        this.view_change(cx, |view| view.grid.inspector = false)
                                    },
                                    copy: |this, text, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                        this.notify("Copied.", cx);
                                    },
                                    edit: None,
                                    can_edit: None,
                                    resize: Some(|this, width, _, cx| {
                                        this.view_change(cx, |view| {
                                            view.grid.inspector_width = width
                                        });
                                        if let Some(width) = width {
                                            this.prefs
                                                .sidebar_widths
                                                .insert("inspector".into(), width);
                                        } else {
                                            this.prefs.sidebar_widths.remove("inspector");
                                        }
                                        this.persist(cx);
                                    }),
                                },
                                cx,
                            ))
                        })
                    })
                    .when(
                        page.is_none()
                            && view.stage == QueryStage::Idle
                            && view.error.is_none()
                            && view.outcome.is_none(),
                        |d| d.child(empty("Run a query", "Results will appear here.", p)),
                    ),
            )
            .when_some(page, |d, page| {
                d.child(render_pager(
                    Some(page),
                    offset,
                    false,
                    results.map(|p| p.total.unwrap_or(p.rows.len() as u64)),
                    p,
                    PagerHandlers::<Self> {
                        previous: |this, _, cx| this.view_change(cx, |view| view.page_by(-1)),
                        next: |this, _, cx| this.view_change(cx, |view| view.page_by(1)),
                    },
                    cx,
                ))
                .when(results.is_some_and(|p| p.has_more), |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .px(px(12.))
                            .py(px(6.))
                            .child(format!(
                                "Showing the first {} rows. Narrow the query to see more.",
                                results.map_or(0, |p| p.rows.len())
                            )),
                    )
                })
            });
        let split_height = (window.viewport_size().height - px(180.)).max(px(150.));
        let maximum_editor_height = (split_height * 0.62).max(px(95.));
        let editor_height = view
            .editor_height
            .map(|height| height.clamp(px(95.), maximum_editor_height));
        let clear_drag = cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.view_change(cx, |view| view.editor_drag = None);
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                div()
                    .id("query-split")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if let Some(view) = this.query_views.get_mut(&this.prefs.active)
                            && let Some((origin, start)) = view.editor_drag
                        {
                            view.editor_height = Some(
                                (start + event.position.y - origin)
                                    .clamp(px(95.), maximum_editor_height),
                            );
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, clear_drag)
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _cx| {
                            if let Some(view) = this.query_views.get_mut(&this.prefs.active) {
                                view.editor_drag = None;
                            }
                        }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .relative()
                            .h(relative(0.39))
                            .when_some(editor_height, |d, height| d.h(height))
                            .min_h(px(95.))
                            .overflow_hidden()
                            .child(view.editor.clone())
                            .child(
                                div()
                                    .id("query-resize")
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(px(5.))
                                    .cursor(CursorStyle::ResizeUpDown)
                                    .hover(move |d| d.bg(p.selected))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                            this.view_change(cx, |view| {
                                                if event.click_count == 2 {
                                                    view.editor_height = None;
                                                } else {
                                                    view.editor_drag = Some((
                                                        event.position.y,
                                                        editor_height
                                                            .unwrap_or(split_height * 0.39),
                                                    ));
                                                }
                                            });
                                        }),
                                    ),
                            ),
                    )
                    .child(pane),
            )
            .into_any_element()
    }

    fn update_location(&mut self, tab: &str, value: String, cx: &mut Context<Self>) {
        if let Some(Tab::Query { location, .. }) =
            self.prefs.tabs.iter_mut().find(|item| item.id() == tab)
        {
            if let Some(view) = self.query_views.get_mut(tab)
                && view
                    .error
                    .as_ref()
                    .is_some_and(|error| error.starts_with("Location "))
            {
                view.error = None;
            }
            *location = Some(value);
            self.persist(cx);
            cx.notify();
        }
    }

    fn view_change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut QueryView)) {
        if let Some(view) = self.query_views.get_mut(&self.prefs.active) {
            change(view);
            cx.notify();
        }
    }

    fn format_query(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.query_views.get_mut(&self.prefs.active) {
            view.error = view
                .editor
                .update(cx, |editor, cx| editor.format(cx))
                .err()
                .map(str::to_owned);
            cx.notify();
        }
    }

    fn save_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Tab::Query { id, title, sql, .. }) = self.active().cloned()
            && !sql.trim().is_empty()
        {
            self.saved_title
                .update(cx, |editor, cx| editor.set_text(title, cx));
            self.show_dialog(Dialog::SaveSql { tab: id }, window, cx);
            self.saved_title.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    fn prepare_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let Some(Tab::Query {
            id, connection_id, ..
        }) = self.active().cloned()
        else {
            return;
        };
        if !self.online(&connection_id) {
            return;
        }
        let Some(profile) = self.profile(&connection_id) else {
            return;
        };
        let Some(view) = self.query_views.get_mut(&id) else {
            return;
        };
        if view.stage != QueryStage::Idle {
            return;
        }
        if view.confirmation.is_some() {
            self.show_dialog(Dialog::ConfirmSql { tab: id }, window, cx);
            return;
        }
        let sql = view.editor.read(cx).statement();
        if sql.trim().is_empty() {
            return;
        }
        let location = view.location.as_ref().map(|editor| {
            let current = editor.read(cx).text().trim();
            if current.is_empty() {
                profile.location.clone()
            } else {
                current.into()
            }
        });
        view.error = None;
        view.outcome = None;
        if profile.engine == Engine::Bigquery {
            view.set_stage(QueryStage::Estimating, cx);
            let generation = self.connection_generation.get(&connection_id).copied();
            let workspace = self.desktop.workspace.clone();
            let source = sql.clone();
            let region = location.clone();
            let connection = connection_id.clone();
            let task = self.runtime.spawn(async move {
                workspace
                    .estimate(&connection, &source, region.as_deref())
                    .await
            });
            cx.spawn_in(window, async move |entity, cx| {
                let result = task
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.message));
                let _ = entity.update_in(cx, |this, window, cx| {
                    let still_online = this.online(&connection_id)
                        && this.connection_generation.get(&connection_id).copied() == generation;
                    let Some(view) = this.query_views.get_mut(&id) else {
                        return;
                    };
                    view.set_stage(QueryStage::Idle, cx);
                    if !still_online {
                        view.error = Some("The connection was closed.".into());
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok(estimate) if estimate.exceeds_limit => {
                            view.error = Some(
                                "The estimate exceeds this profile’s maximum billable bytes."
                                    .into(),
                            )
                        }
                        Ok(estimate) => {
                            view.confirmation = Some(Confirmation {
                                sql,
                                location,
                                estimate: Some(estimate),
                            });
                            if this.prefs.active == id && this.dialog.is_none() {
                                this.show_dialog(Dialog::ConfirmSql { tab: id }, window, cx);
                            }
                        }
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        } else if profile.environment == "production" {
            view.confirmation = Some(Confirmation {
                sql,
                location,
                estimate: None,
            });
            self.show_dialog(Dialog::ConfirmSql { tab: id }, window, cx);
        } else {
            self.execute_query(id, sql, location, false, cx);
        }
    }

    fn execute_query(
        &mut self,
        tab: String,
        sql: String,
        location: Option<String>,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.query_views.get(&tab) else {
            return;
        };
        let connection = view.connection.clone();
        if !self.online(&connection) {
            return;
        }
        let Some(view) = self.query_views.get_mut(&tab) else {
            return;
        };
        view.confirmation = None;
        view.error = None;
        view.outcome = None;
        view.set_stage(QueryStage::Running, cx);
        if self.prefs.history_enabled {
            let title = self
                .prefs
                .tabs
                .iter()
                .find(|item| item.id() == tab)
                .map_or("Query", Tab::title);
            self.prefs.history.insert(
                0,
                QueryRecord {
                    id: Uuid::new_v4().to_string(),
                    connection_id: connection.clone(),
                    sql: sql.clone(),
                    title: title.into(),
                    date: chrono::Utc::now().timestamp_millis(),
                },
            );
            self.prefs.history.truncate(100);
            self.persist(cx);
        }
        let workspace = self.desktop.workspace.clone();
        let operation = tab.clone();
        let task = self.runtime.spawn(async move {
            workspace
                .run(&connection, operation, &sql, location.as_deref(), confirmed)
                .await
        });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                let Some(view) = this.query_views.get_mut(&tab) else {
                    return;
                };
                view.set_stage(QueryStage::Idle, cx);
                match result {
                    Ok(Ok(page)) => {
                        view.results = Some(Arc::new(page));
                        view.offset = 0;
                        view.page_by(0);
                    }
                    Ok(Err(error)) if error.code == "cancelled" => {
                        view.outcome = Some("Query canceled.".into())
                    }
                    Ok(Err(error)) => view.error = Some(error.message),
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_query(&mut self, cx: &mut Context<Self>) {
        let tab = self.prefs.active.clone();
        let Some(view) = self.query_views.get_mut(&tab) else {
            return;
        };
        if view.stage != QueryStage::Running {
            return;
        }
        view.set_stage(QueryStage::Cancelling, cx);
        let workspace = self.desktop.workspace.clone();
        let operation = tab.clone();
        let task = self
            .runtime
            .spawn(async move { workspace.cancel(&operation).await });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update(cx, |this, cx| {
                if let Some(view) = this.query_views.get_mut(&tab)
                    && view.stage == QueryStage::Cancelling
                    && let Err(error) = result
                {
                    view.error = Some(error);
                    view.set_stage(QueryStage::Running, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn copy_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.query_views.get(&self.prefs.active)
            && let (Some(index), Some(page)) = (view.grid.selected, view.page.as_deref())
            && copy_row(page, index, cx)
        {
            self.notify("Row copied.", cx);
        }
    }

    fn export_query(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        let id = self.prefs.active.clone();
        let name = self
            .active()
            .map_or_else(|| "Query".to_string(), |tab| tab.title().to_string());
        let Some(view) = self.query_views.get_mut(&id) else {
            return;
        };
        let Some(page) = &view.results else { return };
        view.grid.export_open = false;
        view.grid.export_busy = true;
        let task = export_rows(page, &name, format, &self.runtime, cx);
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(view) = this.query_views.get_mut(&id) {
                    view.grid.export_busy = false;
                }
                match result {
                    Ok(true) => this.notify("Results exported.", cx),
                    Ok(false) => cx.notify(),
                    Err(error) => this.notify(error, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_confirmation(
        &self,
        tab: String,
        cx: &mut Context<Self>,
    ) -> (String, AnyElement, Div) {
        let p = self.palette;
        let Some(view) = self.query_views.get(&tab) else {
            return (String::new(), div().into_any_element(), div());
        };
        let Some(confirm) = &view.confirmation else {
            return (String::new(), div().into_any_element(), div());
        };
        let Some(profile) = self.profile(&view.connection) else {
            return (String::new(), div().into_any_element(), div());
        };
        let production = profile.environment == "production";
        let title = if production {
            "Run in production"
        } else {
            "Run in BigQuery"
        };
        let body = div().flex().flex_col().gap(px(8.))
            .when(production, |d| d.child(notice("This statement will run in production using the permissions of this connection.", p, true)))
            .child(format!("Connection   {}", profile.name))
            .when(profile.engine == Engine::Postgres, |d| d.child(format!("Database   {}", profile.database)))
            .when_some(confirm.estimate.as_ref(), |d, estimate| {
                d.child(format!("Execution project   {}", if profile.billing_project.is_empty() { &profile.project } else { &profile.billing_project }))
                    .child(format!("Location   {}", confirm.location.as_deref().unwrap_or(&profile.location)))
                    .child(format!("Estimated bytes   {}", estimate.bytes.as_deref().map_or_else(|| "Estimate unavailable".into(), byte_label)))
                    .when(!profile.max_bytes_billed.is_empty(), |d| d.child(format!("Max billable bytes   {}", byte_label(&profile.max_bytes_billed))))
            })
            .child(div().p(px(10.)).bg(p.deep).rounded(px(7.)).font_family("Menlo").text_size(px(11.)).child(confirm.sql.clone()));
        let footer = div()
            .flex()
            .flex_1()
            .justify_end()
            .gap(px(7.))
            .child(
                button("cancel-run", "Cancel", p, false)
                    .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
            )
            .child(
                button("run-confirmed", "Run query", p, true).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let confirm = this
                            .query_views
                            .get_mut(&tab)
                            .and_then(|view| view.confirmation.take());
                        if let Some(confirm) = confirm {
                            this.close_dialog(window, cx);
                            this.execute_query(
                                tab.clone(),
                                confirm.sql,
                                confirm.location,
                                true,
                                cx,
                            );
                        }
                    },
                )),
            );
        (title.into(), body.into_any_element(), footer)
    }
}

fn metric(text: String, p: Palette) -> Div {
    div().text_size(px(10.)).text_color(p.muted).child(text)
}

fn byte_label(input: &str) -> String {
    let Ok(value) = input.parse::<f64>() else {
        return input.to_string();
    };
    let mut value = value;
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB", "TiB", "PiB"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    if unit == "B" {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}
