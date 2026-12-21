use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use serde_json::Value;

use crate::context::workspace::{
    domain::{Column, Page},
    infrastructure::desktop::{export_data, ExportFormat},
};

use super::super::theme::Palette;
use super::widgets::{button, empty, icon, mono, tooltip, Button};

type Action<V> = fn(&mut V, &mut Window, &mut Context<V>);
type RowAction<V> = fn(&mut V, usize, &mut Window, &mut Context<V>);
type TextAction<V> = fn(&mut V, String, &mut Window, &mut Context<V>);
type ResizeAction<V> = fn(&mut V, Option<f32>, &mut Window, &mut Context<V>);

pub struct GridState {
    pub selected: Option<usize>,
    pub inspector: bool,
    pub inspector_width: Option<f32>,
    pub export_open: bool,
    pub export_busy: bool,
    scroll_x: ScrollHandle,
    scroll_y: UniformListScrollHandle,
    focus: FocusHandle,
    inspector_scroll: ScrollHandle,
    export_button: ScrollHandle,
    resize_start: Rc<SidebarResize>,
}

impl GridState {
    pub fn new(cx: &mut App) -> Self {
        Self {
            selected: None,
            inspector: false,
            inspector_width: None,
            export_open: false,
            export_busy: false,
            scroll_x: ScrollHandle::new(),
            scroll_y: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            inspector_scroll: ScrollHandle::new(),
            export_button: ScrollHandle::new(),
            resize_start: Rc::default(),
        }
    }

    pub fn reset(&mut self) {
        self.selected = None;
        self.export_open = false;
        self.scroll_x.set_offset(point(px(0.), px(0.)));
        self.scroll_y
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
        self.inspector_scroll.set_offset(point(px(0.), px(0.)));
    }

    pub fn select(&mut self, index: usize) {
        if self.selected != Some(index) {
            self.inspector_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.selected = Some(index);
        self.inspector = true;
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }
}

#[derive(Default)]
pub struct GridOptions<'a> {
    pub sorted: Option<&'a str>,
    pub descending: bool,
    pub sort_disabled: bool,
    pub editing: Option<(usize, &'a str)>,
}

pub struct GridHandlers<V: 'static> {
    pub select: RowAction<V>,
    pub sort: Option<TextAction<V>>,
    pub edit: Option<fn(&mut V, usize, String, &mut Window, &mut Context<V>)>,
}

fn is_numeric(data_type: &str) -> bool {
    let uppercase = data_type.to_ascii_uppercase();
    [
        "UINT",
        "INT",
        "TINYINT",
        "SMALLINT",
        "MEDIUMINT",
        "BIGINT",
        "FLOAT",
        "DOUBLE",
        "NUMERIC",
        "BIGNUMERIC",
        "DECIMAL",
        "REAL",
        "NUMBER",
    ]
    .iter()
    .any(|prefix| uppercase.starts_with(prefix))
}

fn column_width(column: &Column) -> f32 {
    let lowercase = column.data_type.to_ascii_lowercase();
    if column.primary {
        126.
    } else if is_numeric(&column.data_type) {
        108.
    } else if ["date", "time", "json", "record", "struct", "array"]
        .iter()
        .any(|kind| lowercase.contains(kind))
    {
        170.
    } else {
        132.
    }
}

pub(super) fn display_cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "NULL".into(),
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
    }
}

pub(super) fn editable_value<'a>(
    page: &'a Page,
    row: usize,
    column: &str,
) -> Option<&'a Option<String>> {
    let writes = page.row_writes.as_ref()?;
    writes.keys.get(row)?.as_ref()?;
    let write_column = writes.columns.iter().position(|name| name == column)?;
    let value = writes.values.get(row)?.get(write_column)?;
    let field = page.columns.iter().position(|field| field.name == column)?;
    if value.is_none()
        && page
            .rows
            .get(row)?
            .get(field)
            .is_some_and(|value| !value.is_null())
    {
        return None;
    }
    Some(value)
}

fn row_index(palette: Palette, last_border: Rgba) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(46.))
        .h_full()
        .border_r_1()
        .border_color(last_border)
        .font(mono())
        .text_color(palette.muted)
        .text_size(px(11.))
}

fn grid_cell(width: f32, bordered: bool, palette: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .flex_grow(1.)
        .flex_basis(px(width))
        .min_w(px(width))
        .h_full()
        .overflow_hidden()
        .px(px(10.))
        .when(bordered, |el| el.border_r_1().border_color(palette.border))
}

pub fn render_grid<V: 'static>(
    page: &Arc<Page>,
    offset: u64,
    state: &GridState,
    palette: Palette,
    options: GridOptions<'_>,
    handlers: GridHandlers<V>,
    cx: &mut Context<V>,
) -> Div {
    if page.columns.is_empty() {
        let title = if page.affected.is_some() {
            "Statement completed"
        } else {
            "No results"
        };
        let details = page.affected.map(|count| {
            format!(
                "{} {} affected",
                grouped_number(count),
                if count == 1 { "row" } else { "rows" }
            )
        });
        return empty("rows", title, details, palette);
    }

    let total_width = 46. + page.columns.iter().map(column_width).sum::<f32>();
    let selected = state.selected;
    let item_count = page.rows.len();
    let select = handlers.select;
    let focus = state.focus.clone();
    let scroll_y = state.scroll_y.clone();
    let keyboard_scroll = scroll_y.clone();
    let header = div()
        .id("data-header")
        .role(Role::Row)
        .flex()
        .h(px(37.))
        .flex_none()
        .border_b_1()
        .border_color(palette.strong)
        .bg(palette.panel)
        .child(
            row_index(palette, palette.border)
                .id("data-row-header")
                .role(Role::ColumnHeader)
                .aria_label("Row number")
                .aria_column_index(1)
                .child(icon("hash", 12., palette.muted)),
        )
        .children(page.columns.iter().enumerate().map(|(index, column)| {
            let last = index + 1 == page.columns.len();
            let sorted = options.sorted == Some(column.name.as_str());
            let mut cell = grid_cell(column_width(column), !last, palette)
                .id(("data-column", index))
                .role(Role::ColumnHeader)
                .aria_label(column.name.clone())
                .aria_column_index(index + 2)
                .aria_description(if sorted {
                    format!(
                        "{}, sorted {}",
                        column.data_type,
                        if options.descending {
                            "descending"
                        } else {
                            "ascending"
                        }
                    )
                } else {
                    column.data_type.clone()
                })
                .px(px(9.))
                .gap(px(5.))
                .when(column.primary, |el| {
                    el.child(icon("key-round", 12., palette.yellow))
                })
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(column.name.clone()),
                )
                .child(
                    div()
                        .ml_auto()
                        .min_w_0()
                        .text_ellipsis()
                        .font(mono())
                        .text_size(px(9.))
                        .text_color(palette.muted)
                        .child(column.data_type.clone()),
                )
                .when(sorted, |el| {
                    el.child(icon(
                        if options.descending {
                            "arrow-down"
                        } else {
                            "arrow-up"
                        },
                        13.,
                        palette.text,
                    ))
                });
            if let Some(sort) = handlers.sort.filter(|_| !options.sort_disabled) {
                let name = column.name.clone();
                let click_name = name.clone();
                cell = cell
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.hover))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |style| style.bg(palette.selection))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        sort(view, click_name.clone(), window, cx)
                    }))
                    .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            sort(view, name.clone(), window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }));
                cell = tooltip(cell, format!("Sort by {}", column.name), palette);
            }
            cell
        }));

    let page_data = Arc::clone(page);
    let this = cx.weak_entity();
    let editing = options
        .editing
        .map(|(row, column)| (row, column.to_owned()));
    let edit = handlers.edit.filter(|_| !options.sort_disabled);
    let rows = uniform_list("grid-rows", item_count, move |range, _, _| {
        range
            .map(|index| {
                let row = &page_data.rows[index];
                let click_target = this.clone();
                let focus = focus.clone();
                let active = selected == Some(index);
                div()
                    .id(("data-row", index))
                    .role(Role::Row)
                    .aria_row_index(index + 2)
                    .aria_selected(active)
                    .when(active, |el| el.aria_active_descendant())
                    .flex()
                    .items_center()
                    .h(px(34.))
                    .w_full()
                    .border_b_1()
                    .border_color(palette.border)
                    .cursor_pointer()
                    .bg(if active {
                        palette.selected
                    } else if index % 2 == 1 {
                        palette.deep
                    } else {
                        palette.surface
                    })
                    .hover(move |style| {
                        style.bg(if active {
                            palette.selected
                        } else {
                            palette.hover
                        })
                    })
                    .text_color(if active {
                        palette.text
                    } else {
                        palette.secondary
                    })
                    .on_click(move |_, window, cx| {
                        window.focus(&focus, cx);
                        let _ = click_target.update(cx, |view, cx| select(view, index, window, cx));
                    })
                    .child(
                        row_index(palette, palette.border)
                            .id("row-number")
                            .role(Role::RowHeader)
                            .aria_column_index(1)
                            .aria_label(format!("Row {}", offset + index as u64 + 1))
                            .child((offset + index as u64 + 1).to_string()),
                    )
                    .children(page_data.columns.iter().enumerate().map(|(field, column)| {
                        let value = row.get(field);
                        let null = value.is_none_or(Value::is_null);
                        let json = value.is_some_and(|value| value.is_object() || value.is_array());
                        let numeric = is_numeric(&column.data_type);
                        let text = display_cell(value);
                        let editable = edit
                            .filter(|_| editable_value(&page_data, index, &column.name).is_some());
                        let is_editing = editing
                            .as_ref()
                            .is_some_and(|(r, name)| *r == index && *name == column.name);
                        let mut cell = grid_cell(
                            column_width(column),
                            field + 1 != page_data.columns.len(),
                            palette,
                        )
                        .id(("data-field", field))
                        .role(Role::GridCell)
                        .aria_column_index(field + 2)
                        .aria_label(format!("{}: {text}", column.name))
                        .gap(px(4.))
                        .when(is_editing, |el| el.border_1().border_color(palette.accent))
                        .when(numeric && !null, |el| el.justify_end())
                        .when(column.primary && !null, |el| {
                            el.text_color(palette.accent_text)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(null || json, |el| el.text_color(palette.muted))
                        .when(null, |el| el.italic())
                        .when(json, |el| el.child(icon("braces", 13., palette.accent)))
                        .when(numeric || column.primary || null || json, |el| {
                            el.font(mono()).text_size(px(11.))
                        })
                        .child(div().min_w_0().text_ellipsis().child(text.clone()));
                        if let Some(edit) = editable {
                            let this = this.clone();
                            let name = column.name.clone();
                            cell = cell.on_click(move |event, window, cx| {
                                if event.click_count() == 2 {
                                    let _ = this.update(cx, |view, cx| {
                                        edit(view, index, name.clone(), window, cx)
                                    });
                                    cx.stop_propagation();
                                }
                            });
                        }
                        tooltip(
                            cell,
                            if editable.is_some() {
                                format!("{text}\nDouble-click to edit")
                            } else {
                                text
                            },
                            palette,
                        )
                    }))
            })
            .collect()
    })
    .with_sizing_behavior(ListSizingBehavior::Auto)
    .flex_1()
    .min_h_0()
    .track_scroll(&scroll_y);

    div().flex_1().min_w_0().min_h_0().h_full().child(
        div()
            .id("data-grid")
            .size_full()
            .track_focus(&state.focus)
            .tab_stop(true)
            .overflow_x_scroll()
            .track_scroll(&state.scroll_x)
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                let next = match event.keystroke.key.as_str() {
                    "up" => selected.unwrap_or(0).saturating_sub(1),
                    "down" => selected.map_or(0, |row| row.saturating_add(1)),
                    "enter" => selected.unwrap_or(0),
                    _ => return,
                };
                if item_count > 0 {
                    let next = next.min(item_count - 1);
                    select(view, next, window, cx);
                    keyboard_scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h_full()
                    .w_full()
                    .min_w(px(total_width))
                    .text_size(px(12.))
                    .child(header)
                    .child(if item_count == 0 {
                        empty(
                            "table-2",
                            "No rows",
                            Some("No data matches this selection.".into()),
                            palette,
                        )
                        .into_any_element()
                    } else {
                        rows.into_any_element()
                    }),
            ),
    )
}

pub struct InspectorHandlers<V: 'static> {
    pub close: Action<V>,
    pub copy: TextAction<V>,
    pub edit: Option<TextAction<V>>,
    pub can_edit: Option<fn(&Page, usize, &str) -> bool>,
    pub resize: Option<ResizeAction<V>>,
}

pub fn render_inspector<V: 'static>(
    page: &Page,
    offset: u64,
    state: &GridState,
    available_width: Pixels,
    palette: Palette,
    handlers: InspectorHandlers<V>,
    cx: &mut Context<V>,
) -> Div {
    let available_width = f32::from(available_width);
    let maximum = (available_width * 0.55).floor().min(640.);
    let width = clamp_width(
        state
            .resize_start
            .width()
            .or(state.inspector_width)
            .unwrap_or((available_width * 0.36).min(275.)),
        maximum,
    );
    let selected = state
        .selected
        .and_then(|index| page.rows.get(index).map(|row| (index, row)));
    let title = selected.map_or_else(
        || "Inspector".to_owned(),
        |(index, _)| format!("Row {}", offset + index as u64 + 1),
    );
    let close = handlers.close;
    let copy = handlers.copy;
    let edit = handlers.edit;
    div()
        .relative()
        .flex()
        .flex_none()
        .flex_col()
        .w(px(width))
        .min_h_0()
        .border_l_1()
        .border_color(palette.strong)
        .bg(palette.panel)
        .child(
            div()
                .flex()
                .flex_none()
                .h(px(37.))
                .items_center()
                .justify_between()
                .pl(px(11.))
                .pr(px(6.))
                .border_b_1()
                .border_color(palette.border)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
                .child(button(
                    "close-inspector",
                    "Close inspector",
                    Some("x"),
                    Button::Tool,
                    false,
                    palette,
                    cx.listener(move |view, _, window, cx| close(view, window, cx)),
                )),
        )
        .child(
            div()
                .id("inspector-fields")
                .role(Role::Complementary)
                .aria_label("Row inspector")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&state.inspector_scroll)
                .children(selected.map(|(index, row)| {
                    div().children(page.columns.iter().enumerate().map(|(field, column)| {
                        let value = row.get(field);
                        let text = match value {
                            Some(value @ (Value::Array(_) | Value::Object(_))) => {
                                serde_json::to_string_pretty(value)
                                    .unwrap_or_else(|_| display_cell(Some(value)))
                            }
                            _ => display_cell(value),
                        };
                        let copied = text.clone();
                        let name = column.name.clone();
                        let allow_edit = handlers.can_edit.is_some_and(|f| f(page, index, &name));
                        let editing = edit.filter(|_| allow_edit);
                        let label = format!("Copy {name}");
                        div()
                            .flex()
                            .flex_col()
                            .border_b_1()
                            .border_color(palette.border)
                            .px(px(11.))
                            .pt(px(6.))
                            .pb(px(9.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child(
                                        div().min_w_0().text_ellipsis().child(column.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .ml_auto()
                                            .min_w_0()
                                            .text_ellipsis()
                                            .font(mono())
                                            .text_size(px(9.))
                                            .child(column.data_type.clone()),
                                    )
                                    .children(editing.map(|edit| {
                                        button(
                                            ("edit-inspector-field", field),
                                            format!("Edit {name}"),
                                            Some("pencil"),
                                            Button::Tool,
                                            false,
                                            palette,
                                            cx.listener(move |view, _, window, cx| {
                                                edit(view, name.clone(), window, cx)
                                            }),
                                        )
                                    }))
                                    .child(button(
                                        ("copy-inspector-field", field),
                                        label,
                                        Some("copy"),
                                        Button::Tool,
                                        false,
                                        palette,
                                        cx.listener(move |view, _, window, cx| {
                                            copy(view, copied.clone(), window, cx)
                                        }),
                                    )),
                            )
                            .child(
                                div()
                                    .font(mono())
                                    .text_size(px(11.))
                                    .line_height(px(17.))
                                    .when(value.is_none_or(Value::is_null), |el| {
                                        el.italic().text_color(palette.muted)
                                    })
                                    .child(text),
                            )
                    }))
                }))
                .when(selected.is_none(), |el| {
                    el.child(
                        div()
                            .px(px(11.))
                            .py(px(17.))
                            .text_size(px(12.))
                            .text_color(palette.muted)
                            .child("Select a row to inspect its values."),
                    )
                }),
        )
        .children(handlers.resize.map(|resize| {
            sidebar_resizer(
                "inspector-resizer",
                width,
                maximum,
                palette,
                Rc::clone(&state.resize_start),
                cx,
                resize,
            )
        }))
}

pub(super) fn clamp_width(width: f32, maximum: f32) -> f32 {
    width.clamp(160_f32.min(maximum), maximum)
}

#[derive(Default)]
pub(super) struct SidebarResize {
    start: Cell<Option<(Pixels, f32)>>,
    draft: Cell<Option<f32>>,
}

impl SidebarResize {
    pub(super) fn width(&self) -> Option<f32> {
        self.draft.get()
    }
}

struct SidebarDrag {
    state: Rc<SidebarResize>,
}

impl Render for SidebarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) fn sidebar_resizer<V: 'static>(
    id: &'static str,
    width: f32,
    maximum: f32,
    palette: Palette,
    state: Rc<SidebarResize>,
    cx: &mut Context<V>,
    resize: ResizeAction<V>,
) -> Stateful<Div> {
    let down = Rc::clone(&state);
    let drag = SidebarDrag {
        state: Rc::clone(&state),
    };
    let commit = |state: Rc<SidebarResize>| {
        cx.listener(move |view, _: &MouseUpEvent, window, cx| {
            if state.start.take().is_some() {
                if let Some(width) = state.draft.take() {
                    resize(view, Some(width), window, cx);
                }
                cx.notify();
            }
        })
    };
    let up = commit(Rc::clone(&state));
    let up_outside = commit(Rc::clone(&state));
    let weak = cx.weak_entity();
    div()
        .id(id)
        .role(Role::Splitter)
        .aria_label(if id == "inspector-resizer" {
            "Resize Row inspector"
        } else {
            "Resize Selected definition"
        })
        .aria_orientation(Orientation::Vertical)
        .aria_min_numeric_value(f64::from(160_f32.min(maximum)))
        .aria_max_numeric_value(f64::from(maximum))
        .aria_numeric_value(f64::from(width))
        .aria_numeric_value_step(16.)
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-3.))
        .w(px(7.))
        .flex_none()
        .cursor(CursorStyle::ResizeColumn)
        .focusable()
        .tab_stop(true)
        .hover(move |el| el.bg(palette.strong))
        .focus_visible(move |el| el.bg(palette.accent))
        .on_mouse_down(MouseButton::Left, move |event, _, _| {
            down.draft.set(None);
            down.start.set(Some((event.position.x, width)));
        })
        .on_drag(drag, |drag, _, _, cx| {
            cx.new(|_| SidebarDrag {
                state: Rc::clone(&drag.state),
            })
        })
        .on_drag_move::<SidebarDrag>(move |event, _, cx| {
            if !Rc::ptr_eq(&event.drag(cx).state, &state) {
                return;
            }
            if let Some((x, width)) = state.start.get() {
                state.draft.set(Some(
                    clamp_width(width + f32::from(x - event.event.position.x), maximum).round(),
                ));
                let _ = weak.update(cx, |_, cx| cx.notify());
            }
        })
        .on_mouse_up(MouseButton::Left, up)
        .on_mouse_up_out(MouseButton::Left, up_outside)
        .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
            if event.click_count() == 2 {
                resize(view, None, window, cx);
            }
        }))
        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
            let next = match event.keystroke.key.as_str() {
                "left" => width + 16.,
                "right" => width - 16.,
                "home" => 160.,
                "end" => maximum,
                _ => return,
            };
            resize(view, Some(clamp_width(next, maximum)), window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }))
}

pub struct GridActionHandlers<V: 'static> {
    pub toggle_inspector: Action<V>,
    pub copy: Action<V>,
    pub toggle_export: Action<V>,
    pub export: fn(&mut V, ExportFormat, &mut Window, &mut Context<V>),
}

pub fn render_grid_actions<V: 'static>(
    page: Option<&Page>,
    state: &GridState,
    palette: Palette,
    handlers: GridActionHandlers<V>,
    cx: &mut Context<V>,
) -> Div {
    let can_export = page.is_some_and(|page| !page.columns.is_empty() && !page.rows.is_empty());
    let can_copy = state
        .selected
        .is_some_and(|index| page.is_some_and(|page| index < page.rows.len()));
    let copy = handlers.copy;
    let toggle_export = handlers.toggle_export;
    let toggle_inspector = handlers.toggle_inspector;
    let export = handlers.export;
    let export_button = state.export_button.clone();
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .child(button(
            "copy-selected-row",
            "Copy selected row",
            Some("copy"),
            Button::Tool,
            !can_copy,
            palette,
            cx.listener(move |view, _, window, cx| copy(view, window, cx)),
        ))
        .child(
            div()
                .relative()
                .child(
                    button(
                        "export-data",
                        "Export",
                        Some("download"),
                        Button::Secondary,
                        !can_export || state.export_busy,
                        palette,
                        cx.listener(move |view, _, window, cx| toggle_export(view, window, cx)),
                    )
                    .track_scroll(&state.export_button)
                    .aria_expanded(state.export_open),
                )
                .when(state.export_open && can_export, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(32.))
                            .right_0()
                            .w(px(176.))
                            .h_0()
                            .child(
                                deferred(
                                    anchored().snap_to_window().child(
                                        div()
                                            .id("export-options")
                                            .role(Role::Menu)
                                            .aria_label("Export rows")
                                            .occlude()
                                            .w(px(176.))
                                            .p(px(4.))
                                            .rounded(px(7.))
                                            .border_1()
                                            .border_color(palette.strong)
                                            .bg(palette.raised)
                                            .shadow_md()
                                            .on_mouse_down_out(cx.listener(
                                                move |view, event: &MouseDownEvent, window, cx| {
                                                    // Clicking the export button is handled by its own click handler.
                                                    if !export_button
                                                        .bounds()
                                                        .contains(&event.position)
                                                    {
                                                        toggle_export(view, window, cx);
                                                    }
                                                },
                                            ))
                                            .on_key_down(cx.listener(
                                                move |view, event: &KeyDownEvent, window, cx| {
                                                    if event.keystroke.key == "escape" {
                                                        toggle_export(view, window, cx);
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                            .child(button(
                                                "export-csv",
                                                "Export rows as CSV",
                                                None,
                                                Button::Menu,
                                                false,
                                                palette,
                                                cx.listener(move |view, _, window, cx| {
                                                    export(view, ExportFormat::Csv, window, cx)
                                                }),
                                            ))
                                            .child(button(
                                                "export-json",
                                                "Export rows as JSON",
                                                None,
                                                Button::Menu,
                                                false,
                                                palette,
                                                cx.listener(move |view, _, window, cx| {
                                                    export(view, ExportFormat::Json, window, cx)
                                                }),
                                            )),
                                    ),
                                )
                                .priority(2),
                            ),
                    )
                }),
        )
        .child(
            button(
                "toggle-inspector",
                if state.inspector {
                    "Hide inspector"
                } else {
                    "Show inspector"
                },
                Some("panel-right"),
                if state.inspector {
                    Button::SelectedTool
                } else {
                    Button::Tool
                },
                false,
                palette,
                cx.listener(move |view, _, window, cx| toggle_inspector(view, window, cx)),
            )
            .aria_toggled(if state.inspector {
                Toggled::True
            } else {
                Toggled::False
            }),
        )
}

pub struct PagerHandlers<V: 'static> {
    pub previous: Action<V>,
    pub next: Action<V>,
}

pub fn render_pager<V: 'static>(
    page: Option<&Page>,
    offset: u64,
    loading: bool,
    reported_total: Option<u64>,
    palette: Palette,
    handlers: PagerHandlers<V>,
    cx: &mut Context<V>,
) -> Div {
    let rows = page.map_or(0, |page| page.rows.len());
    let total = reported_total.or_else(|| page.and_then(|page| page.total));
    let plural = |count| if count == 1 { "row" } else { "rows" };
    let count = match total {
        Some(total) => format!("{} {}", grouped_number(total), plural(total)),
        None if rows > 0 => format!("{rows} {} on this page", plural(rows as u64)),
        None => "0 rows".into(),
    };
    let mut range = if rows > 0 {
        format!("{}–{}", offset + 1, offset + rows as u64)
    } else {
        "0".into()
    };
    if let Some(total) = total {
        range.push_str(&format!(" of {}", grouped_number(total)));
    }
    let previous = handlers.previous;
    let next = handlers.next;
    div()
        .flex()
        .flex_none()
        .h(px(36.))
        .items_center()
        .justify_between()
        .px(px(12.))
        .gap(px(8.))
        .border_t_1()
        .border_color(palette.border)
        .bg(palette.deep)
        .text_size(px(11.))
        .text_color(palette.muted)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon("rows", 14., palette.muted))
                .child(count),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(
                    page.filter(|page| page.elapsed_ms > 0)
                        .map(|page| div().mr(px(9.)).child(format!("{} ms", page.elapsed_ms))),
                )
                .child(range)
                .child(button(
                    "previous-page",
                    "Previous page",
                    Some("arrow-left"),
                    Button::Tool,
                    loading || offset == 0,
                    palette,
                    cx.listener(move |view, _, window, cx| previous(view, window, cx)),
                ))
                .child(button(
                    "next-page",
                    "Next page",
                    Some("arrow-right"),
                    Button::Tool,
                    loading || !page.is_some_and(|page| page.has_more),
                    palette,
                    cx.listener(move |view, _, window, cx| next(view, window, cx)),
                )),
        )
}

fn grouped_number(count: u64) -> String {
    let digits = count.to_string();
    let mut pretty = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index != 0 && (digits.len() - index) % 3 == 0 {
            pretty.push(',');
        }
        pretty.push(digit);
    }
    pretty
}

pub fn copy_row(page: &Page, selected: usize, cx: &mut App) -> bool {
    let Some(row) = page.rows.get(selected) else {
        return false;
    };
    let value = row
        .iter()
        .map(|value| display_cell(Some(value)))
        .collect::<Vec<_>>()
        .join("\t");
    cx.write_to_clipboard(ClipboardItem::new_string(value));
    true
}

pub fn export_rows(
    page: &Page,
    name: &str,
    format: ExportFormat,
    runtime: &tokio::runtime::Handle,
    cx: &mut App,
) -> Task<Result<bool, String>> {
    let directory = std::env::var_os("HOME").map_or_else(|| ".".into(), std::path::PathBuf::from);
    let default_name = format.suggested_file_name(name);
    let path = cx.prompt_for_new_path(&directory, Some(&default_name));
    let columns = page
        .columns
        .iter()
        .map(|column| column.name.clone())
        .collect::<Vec<_>>();
    let rows = page.rows.clone();
    let runtime = runtime.clone();
    cx.spawn(async move |_| {
        let result = path
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        let Some(path) = result else {
            return Ok(false);
        };
        runtime
            .spawn(export_data(path, format, columns, rows))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.message)?;
        Ok(true)
    })
}
