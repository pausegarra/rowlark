use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{prelude::*, *};
use unicode_segmentation::UnicodeSegmentation;

use super::{
    Palette,
    language::{self, LoadCatalog, SqlCatalog, SqlDialect, Suggestion, Token},
    viewport::{EditorViewport, ViewportLayout},
};

const MAX_UNDO: usize = 100;
const INDENT: &str = "  ";
const COMPLETION_VISIBLE: usize = 7;

actions!(
    rowlark_text,
    [
        Backspace,
        ForwardDelete,
        WordBackspace,
        WordDelete,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        LineStart,
        LineEnd,
        DocumentStart,
        DocumentEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Enter,
        RunQuery,
        Complete,
        AcceptCompletion,
        CloseCompletion,
        CharacterPalette,
    ]
);

pub fn register_key_bindings(cx: &mut App) {
    let context = Some("RowlarkText");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", ForwardDelete, context),
        KeyBinding::new("alt-backspace", WordBackspace, context),
        KeyBinding::new("alt-delete", WordDelete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("alt-left", WordLeft, context),
        KeyBinding::new("alt-right", WordRight, context),
        KeyBinding::new("cmd-left", LineStart, context),
        KeyBinding::new("cmd-right", LineEnd, context),
        KeyBinding::new("home", LineStart, context),
        KeyBinding::new("end", LineEnd, context),
        KeyBinding::new("cmd-up", DocumentStart, context),
        KeyBinding::new("cmd-down", DocumentEnd, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("alt-shift-left", SelectWordLeft, context),
        KeyBinding::new("alt-shift-right", SelectWordRight, context),
        KeyBinding::new("cmd-shift-left", SelectLineStart, context),
        KeyBinding::new("cmd-shift-right", SelectLineEnd, context),
        KeyBinding::new("shift-home", SelectLineStart, context),
        KeyBinding::new("shift-end", SelectLineEnd, context),
        KeyBinding::new("cmd-shift-up", SelectDocumentStart, context),
        KeyBinding::new("cmd-shift-down", SelectDocumentEnd, context),
        KeyBinding::new("pageup", PageUp, context),
        KeyBinding::new("pagedown", PageDown, context),
        KeyBinding::new("shift-pageup", SelectPageUp, context),
        KeyBinding::new("shift-pagedown", SelectPageDown, context),
        KeyBinding::new("cmd-a", SelectAll, context),
        KeyBinding::new("cmd-c", Copy, context),
        KeyBinding::new("cmd-x", Cut, context),
        KeyBinding::new("cmd-v", Paste, context),
        KeyBinding::new("cmd-z", Undo, context),
        KeyBinding::new("cmd-shift-z", Redo, context),
        KeyBinding::new("enter", Enter, context),
        KeyBinding::new("cmd-enter", RunQuery, context),
        KeyBinding::new("ctrl-enter", RunQuery, context),
        KeyBinding::new("ctrl-space", Complete, context),
        KeyBinding::new("tab", AcceptCompletion, context),
        KeyBinding::new("escape", CloseCompletion, context),
        KeyBinding::new("ctrl-cmd-space", CharacterPalette, context),
    ]);
}

pub fn edit_menu() -> Menu {
    Menu::new("Edit").items([
        MenuItem::action("Undo", Undo),
        MenuItem::action("Redo", Redo),
        MenuItem::separator(),
        MenuItem::action("Cut", Cut),
        MenuItem::action("Copy", Copy),
        MenuItem::action("Paste", Paste),
        MenuItem::action("Select All", SelectAll),
        MenuItem::separator(),
        MenuItem::action("Emoji & Symbols", CharacterPalette),
    ])
}

pub enum SqlEditorEvent {
    Changed(String),
    Run,
    Submit,
    LoadNamespace(String),
    LoadColumns { namespace: String, table: String },
}

impl EventEmitter<SqlEditorEvent> for SqlEditor {}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mode {
    Sql(SqlDialect),
    Field { masked: bool },
    TextArea,
}

impl Mode {
    pub fn single_line(self) -> bool {
        matches!(self, Self::Field { .. })
    }
    pub fn shows_gutter(self) -> bool {
        matches!(self, Self::Sql(_))
    }
    pub fn masked(self) -> bool {
        matches!(self, Self::Field { masked: true })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Remove,
    Other,
}

struct Snapshot {
    text: String,
    anchor: usize,
    head: usize,
}

#[derive(Clone, Copy)]
pub(super) enum MouseDrag {
    Selection,
    Scrollbar {
        vertical: bool,
        start: Pixels,
        offset: Pixels,
        scale: f32,
    },
}

pub(super) struct CompletionPopup {
    pub suggestions: Vec<Suggestion>,
    pub selected: usize,
    pub first_visible: usize,
}

impl CompletionPopup {
    fn move_by(&mut self, step: isize) {
        self.selected =
            (self.selected as isize + step).rem_euclid(self.suggestions.len() as isize) as usize;
        self.first_visible = self
            .first_visible
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(COMPLETION_VISIBLE));
    }
}

pub struct SqlEditor {
    pub(super) text: String,
    pub(super) mode: Mode,
    pub(super) placeholder: SharedString,
    label: SharedString,
    pub(super) palette: Palette,
    pub(super) focus: FocusHandle,
    pub(super) editable: bool,
    pub(super) head: usize,
    anchor: usize,
    pub(super) marked: Option<Range<usize>>,
    pub(super) lines: Vec<usize>,
    pub(super) tokens: Vec<Token>,
    pub(super) layout: Option<ViewportLayout>,
    pub(super) scroll: Point<Pixels>,
    pub(super) reveal_cursor: bool,
    desired_column: Option<usize>,
    pub(super) dragging: Option<MouseDrag>,
    submit_on_enter: bool,
    inline: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<(EditKind, Instant, usize)>,
    composition: Option<Snapshot>,
    catalog: SqlCatalog,
    requested: Option<LoadCatalog>,
    completion_active: bool,
    completion_explicit: bool,
    pub(super) popup: Option<CompletionPopup>,
}

impl SqlEditor {
    pub fn new(text: String, dialect: SqlDialect, cx: &mut Context<Self>) -> Self {
        Self::with_mode(
            text,
            "SELECT …".into(),
            "SQL editor".into(),
            Mode::Sql(dialect),
            cx,
        )
    }

    pub fn field(
        text: String,
        placeholder: impl Into<SharedString>,
        masked: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.into();
        Self::with_mode(
            text,
            placeholder.clone(),
            placeholder,
            Mode::Field { masked },
            cx,
        )
    }

    pub fn text_area(
        text: String,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.into();
        Self::with_mode(text, placeholder.clone(), placeholder, Mode::TextArea, cx)
    }

    fn with_mode(
        text: String,
        placeholder: SharedString,
        label: SharedString,
        mode: Mode,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self {
            text: normalize_text(&text, mode),
            mode,
            placeholder,
            label,
            palette: Palette::new(false),
            focus: cx.focus_handle().tab_stop(true),
            editable: true,
            head: 0,
            anchor: 0,
            marked: None,
            lines: Vec::new(),
            tokens: Vec::new(),
            layout: None,
            scroll: point(px(0.), px(0.)),
            reveal_cursor: false,
            desired_column: None,
            dragging: None,
            submit_on_enter: false,
            inline: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            composition: None,
            catalog: SqlCatalog::default(),
            requested: None,
            completion_active: false,
            completion_explicit: false,
            popup: None,
        };
        editor.update_document();
        editor
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn statement(&self) -> String {
        language::statement(&self.text, &self.tokens, self.selection())
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        let text = normalize_text(&text, self.mode);
        if self.text == text {
            return;
        }
        self.replace_document(text);
        self.undo.clear();
        self.redo.clear();
        self.close_completion();
        cx.notify();
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        if self.palette.dark != palette.dark {
            self.palette = palette;
            cx.notify();
        }
    }

    pub fn set_editable(&mut self, editable: bool, cx: &mut Context<Self>) {
        if self.editable != editable {
            self.editable = editable;
            self.close_completion();
            cx.notify();
        }
    }

    pub fn set_label(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        let label = label.into();
        if self.label != label {
            self.label = label;
            cx.notify();
        }
    }

    pub fn set_inline(&mut self, inline: bool, cx: &mut Context<Self>) {
        self.inline = inline;
        cx.notify();
    }

    pub fn set_submit_on_enter(&mut self, submit: bool, _cx: &mut Context<Self>) {
        self.submit_on_enter = submit;
    }

    pub fn set_catalog(&mut self, catalog: SqlCatalog, cx: &mut Context<Self>) {
        if self.catalog != catalog {
            self.catalog = catalog;
            self.requested = None;
            self.refresh_completion(cx);
            cx.notify();
        }
    }

    pub fn format(&mut self, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let Mode::Sql(dialect) = self.mode else {
            return Ok(());
        };
        if self.text.trim().is_empty() {
            return Ok(());
        }
        let formatted = language::format_sql(&self.text, dialect)?;
        if formatted != self.text {
            self.remember(EditKind::Other, false);
            self.replace_document(formatted);
            self.close_completion();
            self.emit_changed(cx);
        }
        Ok(())
    }

    fn replace_document(&mut self, text: String) {
        self.text = text;
        let offset = self
            .text
            .floor_char_boundary(self.head.min(self.text.len()));
        self.head = offset;
        self.anchor = offset;
        self.marked = None;
        self.composition = None;
        self.reveal_cursor = true;
        self.update_document();
    }

    fn update_document(&mut self) {
        self.lines.clear();
        self.lines.push(0);
        self.lines
            .extend(self.text.match_indices('\n').map(|(index, _)| index + 1));
        if let Mode::Sql(dialect) = self.mode {
            self.tokens = language::tokens(&self.text, dialect);
        }
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(SqlEditorEvent::Changed(self.text.clone()));
        cx.notify();
    }

    pub(super) fn selection(&self) -> Range<usize> {
        self.head.min(self.anchor)..self.head.max(self.anchor)
    }

    pub(super) fn line_for(&self, offset: usize) -> usize {
        self.lines
            .partition_point(|start| *start <= offset)
            .saturating_sub(1)
    }

    pub(super) fn line_range(&self, line: usize) -> Range<usize> {
        let start = self.lines[line];
        let end = self
            .lines
            .get(line + 1)
            .map_or(self.text.len(), |next| next - 1);
        start..end
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            head: self.head,
        }
    }

    fn remember(&mut self, kind: EditKind, coalesce: bool) {
        let now = Instant::now();
        let grouped = coalesce
            && self.last_edit.is_some_and(|(previous, time, head)| {
                kind == previous && time.elapsed() < Duration::from_millis(650) && head == self.head
            });
        if !grouped {
            self.push_undo(self.snapshot());
        }
        self.redo.clear();
        self.last_edit = Some((kind, now, self.head));
    }

    fn push_undo(&mut self, snapshot: Snapshot) {
        self.undo.push(snapshot);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }

    fn replace_selection(
        &mut self,
        range: Range<usize>,
        inserted: &str,
        kind: EditKind,
        coalesce: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable || (range.is_empty() && inserted.is_empty()) {
            return;
        }
        let composing = self.composition.take();
        if let Some(snapshot) = composing {
            self.push_undo(snapshot);
            self.redo.clear();
            self.last_edit = None;
        } else {
            self.remember(kind, coalesce);
        }
        let after = range.start + inserted.len();
        self.text.replace_range(range, inserted);
        self.anchor = after;
        self.head = after;
        self.marked = None;
        if let Some((_, _, head)) = &mut self.last_edit {
            *head = after;
        }
        self.update_document();
        self.reveal_cursor = true;
        self.desired_column = None;
        window.notify_text_input_changed(&self.focus);
        self.emit_changed(cx);
    }

    fn undo_redo(&mut self, redo: bool, window: &Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let from = if redo { &mut self.redo } else { &mut self.undo };
        let Some(snapshot) = from.pop() else { return };
        let old = self.snapshot();
        if redo {
            self.push_undo(old);
        } else {
            self.redo.push(old);
        }
        self.text = snapshot.text;
        self.head = snapshot.head;
        self.anchor = snapshot.anchor;
        self.marked = None;
        self.composition = None;
        self.last_edit = None;
        self.desired_column = None;
        self.reveal_cursor = true;
        self.update_document();
        self.close_completion();
        window.notify_text_input_changed(&self.focus);
        self.emit_changed(cx);
    }

    fn set_cursor(&mut self, offset: usize, extend: bool, window: &Window, cx: &mut Context<Self>) {
        self.head = offset;
        if !extend {
            self.anchor = offset;
        }
        self.last_edit = None;
        self.reveal_cursor = true;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn horizontal(
        &mut self,
        right: bool,
        word: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let selection = self.selection();
        let next = if !extend && !word && !selection.is_empty() {
            if right {
                selection.end
            } else {
                selection.start
            }
        } else if word {
            word_boundary(&self.text, self.head, right)
        } else {
            grapheme_boundary(&self.text, self.head, right)
        };
        self.close_completion();
        self.desired_column = None;
        self.set_cursor(next, extend, window, cx);
    }

    fn vertical(
        &mut self,
        direction: isize,
        extend: bool,
        page: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !extend && !page {
            if let Some(popup) = &mut self.popup {
                popup.move_by(direction);
                cx.notify();
                return;
            }
        }
        if self.mode.single_line() || self.marked.is_some() {
            cx.propagate();
            return;
        }
        self.close_completion();
        let row = self.line_for(self.head);
        let column = *self.desired_column.get_or_insert_with(|| {
            self.text[self.lines[row]..self.head]
                .graphemes(true)
                .count()
        });
        let rows_per_page = self
            .layout
            .as_ref()
            .map_or(10, ViewportLayout::rows_per_page);
        let row = row.saturating_add_signed(if page {
            direction * rows_per_page as isize
        } else {
            direction
        });
        let next = if row >= self.lines.len() {
            self.text.len()
        } else {
            let range = self.line_range(row);
            if direction < 0 && row == 0 && self.line_for(self.head) == 0 {
                0
            } else {
                self.text[range.clone()]
                    .grapheme_indices(true)
                    .nth(column)
                    .map_or(range.end, |(offset, _)| range.start + offset)
            }
        };
        self.set_cursor(next, extend, window, cx);
    }

    fn edge(
        &mut self,
        end: bool,
        document: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let range = if document {
            0..self.text.len()
        } else {
            self.line_range(self.line_for(self.head))
        };
        self.close_completion();
        self.desired_column = None;
        self.set_cursor(
            if end { range.end } else { range.start },
            extend,
            window,
            cx,
        );
    }

    fn delete(&mut self, forward: bool, word: bool, window: &Window, cx: &mut Context<Self>) {
        let mut range = self.selection();
        let coalesce = range.is_empty() && !word;
        if let Some(marked) = &self.marked {
            range = marked.clone();
        } else if range.is_empty() {
            let boundary = if word {
                word_boundary(&self.text, self.head, forward)
            } else {
                grapheme_boundary(&self.text, self.head, forward)
            };
            range = boundary.min(self.head)..boundary.max(self.head);
        }
        self.replace_selection(range, "", EditKind::Remove, coalesce, window, cx);
        self.refresh_completion(cx);
    }

    fn copy(&mut self, cut: bool, window: &Window, cx: &mut Context<Self>) {
        let selection = self.selection();
        if !selection.is_empty() && !self.mode.masked() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.text[selection.clone()].to_owned(),
            ));
            if cut {
                self.close_completion();
                self.replace_selection(selection, "", EditKind::Other, false, window, cx);
            }
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.close_completion();
            let text = normalize_text(&text, self.mode);
            let range = self.marked.clone().unwrap_or_else(|| self.selection());
            self.replace_selection(range, &text, EditKind::Other, false, window, cx);
        }
    }

    fn enter(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            cx.propagate();
            return;
        }
        if self.accept_completion(window, cx) {
            return;
        }
        if self.mode.single_line() || self.submit_on_enter {
            if self.editable {
                cx.emit(SqlEditorEvent::Submit);
            }
            return;
        }
        let range = self.selection();
        let line = self.line_range(self.line_for(range.start));
        let before = &self.text[line.start..range.start];
        let indent = before
            .find(|ch: char| !matches!(ch, ' ' | '\t'))
            .unwrap_or(before.len());
        let extra = if before.trim_end().ends_with('(') && self.mode.shows_gutter() {
            INDENT
        } else {
            ""
        };
        let inserted = format!("\n{}{extra}", &before[..indent]);
        self.replace_selection(range, &inserted, EditKind::Other, false, window, cx);
    }

    fn close_completion(&mut self) {
        self.completion_active = false;
        self.completion_explicit = false;
        self.requested = None;
        self.popup = None;
    }

    fn refresh_completion(&mut self, cx: &mut Context<Self>) {
        let Mode::Sql(dialect) = self.mode else {
            return;
        };
        if !self.completion_active || !self.selection().is_empty() || self.marked.is_some() {
            self.popup = None;
            return;
        }
        let result = language::completions(
            &self.text,
            &self.tokens,
            self.head,
            self.completion_explicit,
            dialect,
            &self.catalog,
        );
        if result.load != self.requested {
            self.requested = result.load.clone();
            match result.load {
                Some(LoadCatalog::Namespace(namespace)) => {
                    cx.emit(SqlEditorEvent::LoadNamespace(namespace))
                }
                Some(LoadCatalog::Columns { namespace, table }) => {
                    cx.emit(SqlEditorEvent::LoadColumns { namespace, table })
                }
                None => {}
            }
        }
        self.popup = (!result.options.is_empty()).then_some(CompletionPopup {
            suggestions: result.options,
            selected: 0,
            first_visible: 0,
        });
        cx.notify();
    }

    fn accept_completion(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(popup) = self.popup.take() else {
            return false;
        };
        if let Some(suggestion) = popup.suggestions.into_iter().nth(popup.selected) {
            self.close_completion();
            self.replace_selection(
                suggestion.replace,
                &suggestion.insert,
                EditKind::Other,
                false,
                window,
                cx,
            );
        }
        true
    }

    fn click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else { return };
        if let Some(drag) = layout.scrollbar_drag(event.position) {
            self.dragging = Some(drag);
            self.close_completion();
            cx.notify();
            window.prevent_default();
            return;
        }
        let offset = layout.index_at(event.position);
        self.focus.focus(window, cx);
        window.request_virtual_keyboard();
        self.close_completion();
        self.desired_column = None;
        self.dragging = Some(MouseDrag::Selection);
        if event.click_count == 2 && !event.modifiers.shift {
            let range = word_at(&self.text, offset);
            self.anchor = range.start;
            self.set_cursor(range.end, true, window, cx);
        } else if event.click_count >= 3 && !event.modifiers.shift {
            let index = self.line_for(offset);
            self.anchor = self.lines[index];
            self.set_cursor(
                self.lines
                    .get(index + 1)
                    .copied()
                    .unwrap_or(self.text.len()),
                true,
                window,
                cx,
            );
        } else {
            self.set_cursor(offset, event.modifiers.shift, window, cx);
        }
    }

    pub(super) fn drag(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let (Some(drag), Some(layout)) = (self.dragging, &self.layout) else {
            return;
        };
        match drag {
            MouseDrag::Selection => {
                self.set_cursor(layout.index_at(event.position), true, window, cx)
            }
            MouseDrag::Scrollbar {
                vertical,
                start,
                offset,
                scale,
            } => {
                if vertical {
                    self.scroll.y = (offset + (event.position.y - start) * scale)
                        .clamp(px(0.), layout.max_scroll.y);
                } else {
                    self.scroll.x = (offset + (event.position.x - start) * scale)
                        .clamp(px(0.), layout.max_scroll.x);
                }
                self.reveal_cursor = false;
                cx.notify();
            }
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else { return };
        let delta = event.delta.pixel_delta(layout.line_height);
        let (x, y) = if event.modifiers.shift && delta.x == px(0.) {
            (delta.y, px(0.))
        } else {
            (delta.x, delta.y)
        };
        let next = point(
            (self.scroll.x - x).clamp(px(0.), layout.max_scroll.x),
            (self.scroll.y - y).clamp(px(0.), layout.max_scroll.y),
        );
        if self.scroll != next {
            self.scroll = next;
            self.reveal_cursor = false;
            self.close_completion();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn completion_element(&self, cx: &mut Context<Self>) -> Option<Div> {
        let popup = self.popup.as_ref()?;
        let layout = self.layout.as_ref()?;
        let caret = layout.caret?;
        let p = self.palette;
        let width = px(280.).min(layout.bounds.size.width - px(8.)).max(px(0.));
        let height = px(25.) * popup.suggestions.len().min(COMPLETION_VISIBLE) as f32 + px(6.);
        let left = (caret.origin.x - layout.bounds.left()).clamp(
            px(2.),
            (layout.bounds.size.width - width - px(2.)).max(px(2.)),
        );
        let below = caret.bottom() - layout.bounds.top();
        let top = if below + height > layout.bounds.size.height
            && caret.top() - layout.bounds.top() >= height
        {
            caret.top() - layout.bounds.top() - height
        } else {
            below
        };
        let options = popup
            .suggestions
            .iter()
            .enumerate()
            .skip(popup.first_visible)
            .take(COMPLETION_VISIBLE)
            .map(|(index, option)| {
                div()
                    .id(("sql-completion", index))
                    .role(Role::ListBoxOption)
                    .aria_selected(index == popup.selected)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .w_full()
                    .h(px(25.))
                    .px(px(7.))
                    .rounded(px(3.))
                    .when(index == popup.selected, |style| {
                        style.bg(p.selected).text_color(p.accent_text)
                    })
                    .hover(move |style| style.bg(p.hover))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _, window, cx| {
                            if let Some(popup) = &mut editor.popup {
                                popup.selected = index;
                            }
                            editor.accept_completion(window, cx);
                            cx.stop_propagation();
                            window.prevent_default();
                        }),
                    )
                    .child(div().truncate().child(option.name.clone()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(p.muted)
                            .child(option.detail.clone()),
                    )
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .absolute()
                .left(left)
                .top(top)
                .w(width)
                .max_h(layout.bounds.size.height)
                .overflow_hidden()
                .border_1()
                .border_color(p.strong)
                .rounded(px(5.))
                .p(px(2.))
                .bg(p.raised)
                .text_size(px(12.))
                .text_color(p.text)
                .child(
                    div()
                        .id("sql-completions")
                        .role(Role::ListBox)
                        .aria_label("SQL completions")
                        .children(options),
                ),
        )
    }
}

impl Focusable for SqlEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SqlEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let single = self.mode.single_line();
        let focused = self.focus.is_focused(window);
        let value = if self.mode.masked() {
            "•".repeat(self.text.graphemes(true).count())
        } else {
            self.text.clone()
        };
        let entity = cx.entity();
        let completion = if focused {
            self.completion_element(cx)
        } else {
            None
        };
        div()
            .id("rowlark-text-editor")
            .relative()
            .key_context("RowlarkText")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus)
            .tab_stop(self.editable)
            .role(if self.mode.masked() {
                Role::PasswordInput
            } else if single {
                Role::TextInput
            } else {
                Role::MultilineTextInput
            })
            .aria_label(if self.label.is_empty() {
                "Text input".into()
            } else {
                self.label.clone()
            })
            .aria_placeholder(self.placeholder.clone())
            .aria_value(value)
            .when(self.editable, |style| {
                style.on_a11y_action(AccessibleAction::SetValue, {
                    let editor = entity.clone();
                    move |data, window, cx| {
                        if let Some(accesskit::ActionData::Value(value)) = data {
                            editor.update(cx, |editor, cx| {
                                let value = normalize_text(value, editor.mode);
                                editor.close_completion();
                                editor.replace_selection(
                                    0..editor.text.len(),
                                    &value,
                                    EditKind::Other,
                                    false,
                                    window,
                                    cx,
                                );
                            });
                        }
                    }
                })
            })
            .when(self.mode.shows_gutter(), |style| {
                style.aria_keyshortcuts("Meta+Enter Control+Enter")
            })
            .when(!self.mode.shows_gutter() && !self.inline, |style| {
                style.rounded(px(6.)).border_1().border_color(if focused {
                    p.primary
                } else {
                    p.strong
                })
            })
            .when(!self.inline, |style| {
                style.bg(if self.mode.shows_gutter() {
                    p.surface
                } else {
                    p.input
                })
            })
            .text_color(if self.editable { p.text } else { p.muted })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::click))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| editor.dragging = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| editor.dragging = None),
            )
            .on_scroll(cx.listener(Self::scroll))
            .on_action(cx.listener(|editor, _: &Backspace, window, cx| {
                editor.delete(false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &ForwardDelete, window, cx| {
                editor.delete(true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &WordBackspace, window, cx| {
                editor.delete(false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &WordDelete, window, cx| {
                editor.delete(true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &Left, window, cx| {
                editor.horizontal(false, false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &Right, window, cx| {
                editor.horizontal(true, false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &WordLeft, window, cx| {
                editor.horizontal(false, true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &WordRight, window, cx| {
                editor.horizontal(true, true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectLeft, window, cx| {
                editor.horizontal(false, false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectRight, window, cx| {
                editor.horizontal(true, false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectWordLeft, window, cx| {
                editor.horizontal(false, true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectWordRight, window, cx| {
                editor.horizontal(true, true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &Up, window, cx| {
                editor.vertical(-1, false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &Down, window, cx| {
                editor.vertical(1, false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectUp, window, cx| {
                editor.vertical(-1, true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectDown, window, cx| {
                editor.vertical(1, true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &PageUp, window, cx| {
                editor.vertical(-1, false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &PageDown, window, cx| {
                editor.vertical(1, false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectPageUp, window, cx| {
                editor.vertical(-1, true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectPageDown, window, cx| {
                editor.vertical(1, true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &LineStart, window, cx| {
                editor.edge(false, false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &LineEnd, window, cx| {
                editor.edge(true, false, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectLineStart, window, cx| {
                editor.edge(false, false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectLineEnd, window, cx| {
                editor.edge(true, false, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &DocumentStart, window, cx| {
                editor.edge(false, true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &DocumentEnd, window, cx| {
                editor.edge(true, true, false, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectDocumentStart, window, cx| {
                editor.edge(false, true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectDocumentEnd, window, cx| {
                editor.edge(true, true, true, window, cx)
            }))
            .on_action(cx.listener(|editor, _: &SelectAll, window, cx| {
                editor.close_completion();
                editor.anchor = 0;
                editor.set_cursor(editor.text.len(), true, window, cx);
            }))
            .on_action(cx.listener(|editor, _: &Copy, window, cx| editor.copy(false, window, cx)))
            .on_action(cx.listener(|editor, _: &Cut, window, cx| editor.copy(true, window, cx)))
            .on_action(cx.listener(|editor, _: &Paste, window, cx| editor.paste(window, cx)))
            .on_action(
                cx.listener(|editor, _: &Undo, window, cx| editor.undo_redo(false, window, cx)),
            )
            .on_action(
                cx.listener(|editor, _: &Redo, window, cx| editor.undo_redo(true, window, cx)),
            )
            .on_action(cx.listener(|editor, _: &Enter, window, cx| editor.enter(window, cx)))
            .on_action(cx.listener(|editor, _: &RunQuery, _, cx| {
                if editor.marked.is_some() {
                    cx.propagate();
                    return;
                }
                match editor.mode {
                    Mode::Sql(_) => cx.emit(SqlEditorEvent::Run),
                    Mode::TextArea | Mode::Field { .. } if editor.editable => {
                        cx.emit(SqlEditorEvent::Submit)
                    }
                    _ => cx.propagate(),
                }
            }))
            .on_action(cx.listener(|editor, _: &Complete, _, cx| {
                if !editor.mode.shows_gutter() || !editor.editable {
                    cx.propagate();
                    return;
                }
                editor.completion_active = true;
                editor.completion_explicit = true;
                editor.refresh_completion(cx);
            }))
            .on_action(cx.listener(|editor, _: &AcceptCompletion, window, cx| {
                if !editor.accept_completion(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|editor, _: &CloseCompletion, _, cx| {
                if editor.popup.is_some() {
                    editor.close_completion();
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .on_action(
                cx.listener(|_: &mut Self, _: &CharacterPalette, window, _| {
                    window.show_character_palette()
                }),
            )
            .child(EditorViewport { editor: entity })
            .children(completion)
    }
}

impl EntityInputHandler for SqlEditor {
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editable
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let outer = from_utf16(&self.text, range);
        *actual = Some(to_utf16(&self.text, outer.clone()));
        if self.mode.masked() {
            Some("•".repeat(self.text[outer].encode_utf16().count()))
        } else {
            Some(self.text[outer].to_owned())
        }
    }

    fn selected_text_range(
        &mut self,
        ignore_disabled: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        (self.editable || ignore_disabled).then(|| UTF16Selection {
            range: to_utf16(&self.text, self.selection()),
            reversed: self.head < self.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = from_utf16(&self.text, range);
        self.anchor = range.start;
        self.set_cursor(range.end, true, window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|range| to_utf16(&self.text, range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        if let Some(snapshot) = self
            .composition
            .take()
            .filter(|snapshot| snapshot.text != self.text)
        {
            self.push_undo(snapshot);
            self.redo.clear();
            self.last_edit = None;
            self.emit_changed(cx);
        }
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable {
            return;
        }
        let text = normalize_text(text, self.mode);
        let range = range
            .map(|range| from_utf16(&self.text, range))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let typing =
            range.is_empty() && self.composition.is_none() && text.graphemes(true).count() == 1;
        self.replace_selection(range, &text, EditKind::Insert, typing, window, cx);
        self.completion_active = typing && !text.chars().any(|ch| ch.is_whitespace());
        self.completion_explicit = false;
        self.refresh_completion(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        next: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable {
            return;
        }
        let text = normalize_text(text, self.mode);
        if self.composition.is_none() {
            self.composition = Some(self.snapshot());
        }
        let range = range
            .map(|range| from_utf16(&self.text, range))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let start = range.start;
        let end = start + text.len();
        self.text.replace_range(range, &text);
        self.marked = (!text.is_empty()).then_some(start..end);
        let selection = next
            .map(|range| from_utf16(&text, range))
            .unwrap_or(text.len()..text.len());
        self.anchor = start + selection.start;
        self.head = start + selection.end;
        self.update_document();
        self.close_completion();
        self.reveal_cursor = true;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.layout
            .as_ref()?
            .selection_bounds(from_utf16(&self.text, range))
            .into_iter()
            .next()
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.layout
            .as_ref()
            .map(|layout| layout.selection_bounds(from_utf16(&self.text, range)))
            .unwrap_or_default()
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        layout.bounds.contains(&position).then(|| {
            self.text[..layout.index_at(position).min(self.text.len())]
                .encode_utf16()
                .count()
        })
    }
}

fn normalize_text(text: &str, mode: Mode) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if mode.single_line() {
        text.replace('\n', " ")
    } else {
        text
    }
}

fn to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    text[..range.start].encode_utf16().count()..text[..range.end].encode_utf16().count()
}

fn from_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let offset = |index| {
        let mut units = 0;
        for (byte, ch) in text.char_indices() {
            if units >= index {
                return byte;
            }
            units += ch.len_utf16();
        }
        text.len()
    };
    offset(range.start)..offset(range.end.max(range.start))
}

fn grapheme_boundary(text: &str, from: usize, right: bool) -> usize {
    if right {
        text[from..]
            .graphemes(true)
            .next()
            .map_or(text.len(), |grapheme| from + grapheme.len())
    } else {
        text[..from]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(offset, _)| offset)
    }
}

fn word_boundary(text: &str, from: usize, right: bool) -> usize {
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    if right {
        let mut chars = text[from..].char_indices().peekable();
        while chars.peek().is_some_and(|(_, ch)| !word(*ch)) {
            chars.next();
        }
        while chars.peek().is_some_and(|(_, ch)| word(*ch)) {
            chars.next();
        }
        chars.next().map_or(text.len(), |(offset, _)| from + offset)
    } else {
        let mut chars = text[..from].char_indices().rev().peekable();
        while chars.peek().is_some_and(|(_, ch)| !word(*ch)) {
            chars.next();
        }
        while chars.peek().is_some_and(|(_, ch)| word(*ch)) {
            chars.next();
        }
        chars
            .next()
            .map_or(0, |(offset, ch)| offset + ch.len_utf8())
    }
}

fn word_at(text: &str, from: usize) -> Range<usize> {
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let next = text[from..].chars().next();
    let previous = text[..from].chars().next_back();
    if next.is_some_and(is_word) || previous.is_some_and(is_word) {
        let left = text[..from]
            .char_indices()
            .rev()
            .find(|&(_, ch)| !is_word(ch))
            .map_or(0, |(offset, ch)| offset + ch.len_utf8());
        let right = text[from..]
            .find(|ch| !is_word(ch))
            .map_or(text.len(), |offset| from + offset);
        left..right
    } else {
        from..grapheme_boundary(text, from, true)
    }
}

#[cfg(test)]
mod tests {
    use super::{from_utf16, grapheme_boundary, to_utf16};

    #[test]
    fn native_offsets_and_grapheme_boundaries_keep_unicode_text_intact() {
        let text = "A🙂e\u{301}漢";
        assert_eq!(from_utf16(text, 1..3), 1..5);
        assert_eq!(to_utf16(text, 1..5), 1..3);
        assert_eq!(grapheme_boundary(text, 5, true), 8);
        assert_eq!(grapheme_boundary(text, 8, false), 5);
        assert_eq!(from_utf16(text, 5..99), 8..11);
    }
}
