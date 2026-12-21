use std::ops::Range;

use gpui::{prelude::*, *};
use unicode_segmentation::UnicodeSegmentation;

use super::{
    Palette,
    editor::{MouseDrag, SqlEditor},
    language::SyntaxColor,
};

const TAB_WIDTH: usize = 4;

pub(super) struct EditorViewport {
    pub editor: Entity<SqlEditor>,
}

pub(super) struct ViewportLayout {
    pub bounds: Bounds<Pixels>,
    pub caret: Option<Bounds<Pixels>>,
    pub line_height: Pixels,
    pub max_scroll: Point<Pixels>,
    scroll: Point<Pixels>,
    gutter: Pixels,
    x: Pixels,
    rows: Vec<VisualLine>,
    active_row: usize,
    selection: Range<usize>,
    palette: Palette,
}

impl ViewportLayout {
    pub fn rows_per_page(&self) -> usize {
        ((self.bounds.size.height / self.line_height).floor() as usize)
            .saturating_sub(1)
            .max(1)
    }

    pub fn index_at(&self, position: Point<Pixels>) -> usize {
        let Some(first) = self.rows.first() else {
            return 0;
        };
        let row = ((position.y - first.top) / self.line_height).floor() as usize;
        let last = &self.rows[self.rows.len() - 1];
        if row >= self.rows.len() {
            return last.range.end;
        }
        let line = &self.rows[row];
        if position.x < self.bounds.left() + self.gutter {
            return line.range.start;
        }
        let display = line.shaped.closest_index_for_x(position.x - self.x);
        line.range.start + line.source_index(display)
    }

    fn thumb(&self, vertical: bool) -> Option<(Bounds<Pixels>, f32)> {
        let horizontal_length = self.bounds.size.width - self.gutter - px(10.);
        let vertical_length = self.bounds.size.height - px(10.);
        let (available, max, offset) = if vertical {
            (vertical_length, self.max_scroll.y, self.scroll.y)
        } else {
            (horizontal_length, self.max_scroll.x, self.scroll.x)
        };
        if available < px(28.) || max <= px(0.) {
            return None;
        }
        let length = (available * (available / (max + available))).max(px(22.));
        let track = available - length;
        let position = track * (offset / max);
        let thumb = if vertical {
            Bounds::new(
                point(
                    self.bounds.right() - px(7.),
                    self.bounds.top() + px(3.) + position,
                ),
                size(px(5.), length),
            )
        } else {
            Bounds::new(
                point(
                    self.bounds.left() + self.gutter + px(3.) + position,
                    self.bounds.bottom() - px(7.),
                ),
                size(length, px(5.)),
            )
        };
        Some((thumb, max / track))
    }

    pub fn scrollbar_drag(&self, position: Point<Pixels>) -> Option<MouseDrag> {
        if self.gutter == px(0.) {
            return None;
        }
        [true, false].into_iter().find_map(|vertical| {
            let (thumb, scale) = self.thumb(vertical)?;
            if !thumb.contains(&position) {
                return None;
            }
            let (start, offset) = if vertical {
                (position.y, self.scroll.y)
            } else {
                (position.x, self.scroll.x)
            };
            Some(MouseDrag::Scrollbar {
                vertical,
                start,
                offset,
                scale,
            })
        })
    }

    pub fn selection_bounds(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        self.rows
            .iter()
            .filter_map(|line| {
                if range.end < line.range.start
                    || range.start > line.range.end
                    || (!range.is_empty() && range.end == line.range.start)
                {
                    return None;
                }
                let start = range.start.max(line.range.start).min(line.range.end);
                let end = range.end.max(line.range.start).min(line.range.end);
                let left = self.x + line.x_at(start);
                let right = self.x
                    + line.x_at(end)
                    + if range.end > line.range.end {
                        px(7.)
                    } else {
                        px(0.)
                    };
                Some(Bounds::new(
                    point(left.min(right), line.top),
                    size((right - left).abs().max(px(1.)), self.line_height),
                ))
            })
            .collect()
    }
}

struct VisualLine {
    range: Range<usize>,
    shaped: ShapedLine,
    number: Option<ShapedLine>,
    top: Pixels,
    /// A sparse source-to-display map is needed when tabs or password graphemes are replaced.
    offsets: Vec<(usize, usize)>,
}

impl VisualLine {
    fn x_at(&self, source: usize) -> Pixels {
        if self.range.is_empty() {
            return px(0.);
        }
        let local = source
            .saturating_sub(self.range.start)
            .min(self.range.len());
        self.shaped
            .x_for_index(display_offset(&self.offsets, local))
    }

    fn source_index(&self, display: usize) -> usize {
        if self.offsets.is_empty() {
            return display.min(self.range.len());
        }
        let next = self.offsets.partition_point(|&(_, end)| end < display);
        let (after, after_display) = self.offsets[next.min(self.offsets.len() - 1)];
        if next == 0 {
            return after;
        }
        let (before, before_display) = self.offsets[next - 1];
        if display.saturating_sub(before_display) < after_display.saturating_sub(display) {
            before
        } else {
            after
        }
    }
}

impl Element for EditorViewport {
    type RequestLayoutState = ();
    type PrepaintState = Option<ViewportLayout>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let editor = self.editor.read(cx);
        let sql = editor.mode.shows_gutter();
        let field = editor.mode.single_line();
        let focused = editor.focus.is_focused(window) && window.is_window_active();
        let line_height = if field {
            bounds.size.height.max(px(1.))
        } else if sql {
            px(18.2)
        } else {
            px(20.)
        };
        let padding_y = if field {
            px(0.)
        } else if sql {
            px(12.)
        } else {
            px(7.)
        };
        let padding_x = if sql { px(12.) } else { px(8.) };
        let font_size = if sql { px(13.) } else { px(12.) };
        let font = if sql {
            font("Menlo")
        } else {
            window.text_style().font()
        };
        let palette = editor.palette;
        let gutter = if sql {
            px(24.) + px(8.) * editor.lines.len().to_string().len()
        } else {
            px(0.)
        };
        let active_row = editor.line_for(editor.head);
        let mut scroll = editor.scroll;
        let max_y = (line_height * editor.lines.len() + padding_y * 2usize - bounds.size.height)
            .max(px(0.));
        if editor.reveal_cursor && focused {
            let cursor_y = padding_y + line_height * active_row;
            if cursor_y < scroll.y {
                scroll.y = cursor_y - padding_y;
            }
            if cursor_y + line_height > scroll.y + bounds.size.height {
                scroll.y = cursor_y + line_height + padding_y - bounds.size.height;
            }
        }
        scroll.y = scroll.y.clamp(px(0.), max_y);
        let start =
            (((scroll.y - padding_y) / line_height).floor() as usize).min(editor.lines.len() - 1);
        let end = (((scroll.y + bounds.size.height - padding_y) / line_height).ceil() as usize + 1)
            .min(editor.lines.len());
        let mut rows = Vec::new();
        let mut max_width = px(0.);
        let text_system = window.text_system();
        for row in start..end {
            let range = editor.line_range(row);
            let raw = &editor.text[range.clone()];
            let placeholder = editor.text.is_empty() && row == 0;
            let (display, offsets) = if placeholder {
                (editor.placeholder.to_string(), Vec::new())
            } else {
                display_text(raw, editor.mode.masked())
            };
            let base_color = if placeholder || !editor.editable {
                palette.muted
            } else {
                palette.text
            };
            let run = |start: usize, end: usize, color: Rgba, marked: bool| TextRun {
                len: display_offset(&offsets, end) - display_offset(&offsets, start),
                font: font.clone(),
                color: color.into(),
                background_color: None,
                underline: marked.then(|| UnderlineStyle {
                    color: Some(color.into()),
                    thickness: px(1.),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let shaped = if placeholder {
                let runs = [run(0, display.len(), base_color, false)];
                text_system.shape_line(display.into(), font_size, &runs, None)
            } else {
                let mut runs = Vec::new();
                let mut at = range.start;
                let mut add_run = |start: usize, end: usize, color: Rgba| {
                    if start >= end {
                        return;
                    }
                    let local = |index| index - range.start;
                    if let Some(marked) = &editor.marked {
                        let from = marked.start.max(start);
                        let to = marked.end.min(end);
                        if from < to {
                            runs.push(run(local(start), local(from), color, false));
                            runs.push(run(local(from), local(to), color, true));
                            runs.push(run(local(to), local(end), color, false));
                            return;
                        }
                    }
                    runs.push(run(local(start), local(end), color, false));
                };
                let token_index = editor
                    .tokens
                    .partition_point(|token| token.range.end <= range.start);
                for token in &editor.tokens[token_index..] {
                    if token.range.start >= range.end {
                        break;
                    }
                    let token_start = token.range.start.max(range.start);
                    let token_end = token.range.end.min(range.end);
                    add_run(at, token_start, base_color);
                    add_run(token_start, token_end, syntax_color(token.color, palette));
                    at = token_end;
                }
                add_run(at, range.end, base_color);
                runs.retain(|run| run.len > 0);
                text_system.shape_line(display.into(), font_size, &runs, None)
            };
            if !placeholder {
                max_width = max_width.max(shaped.width());
            }
            let number = sql.then(|| {
                let number = (row + 1).to_string();
                text_system.shape_line(
                    number.clone().into(),
                    font_size,
                    &[TextRun {
                        len: number.len(),
                        font: font.clone(),
                        color: palette.muted.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                )
            });
            rows.push(VisualLine {
                range,
                offsets,
                shaped,
                number,
                top: bounds.top() + padding_y + line_height * row - scroll.y,
            });
        }
        let available_width = (bounds.size.width - gutter - padding_x * 2usize).max(px(0.));
        let max_x = (max_width - available_width).max(px(0.));
        if editor.reveal_cursor && focused {
            if let Some(line) = active_row.checked_sub(start).and_then(|row| rows.get(row)) {
                let caret_x = line.x_at(editor.head);
                if caret_x < scroll.x {
                    scroll.x = (caret_x - padding_x).max(px(0.));
                }
                if caret_x > scroll.x + available_width {
                    scroll.x = caret_x - available_width;
                }
            }
        }
        scroll.x = scroll.x.clamp(px(0.), max_x);
        let x = bounds.left() + gutter + padding_x - scroll.x;
        let caret = active_row
            .checked_sub(start)
            .and_then(|row| rows.get(row))
            .map(|line| {
                Bounds::new(
                    point(x + line.x_at(editor.head), line.top),
                    size(px(1.), line_height),
                )
            });
        Some(ViewportLayout {
            bounds,
            caret,
            line_height,
            max_scroll: point(max_x, max_y),
            scroll,
            gutter,
            x,
            rows,
            active_row: active_row.saturating_sub(start),
            selection: editor.selection(),
            palette,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(layout) = prepaint.take() else {
            return;
        };
        let editor = self.editor.read(cx);
        let focused = editor.focus.is_focused(window) && window.is_window_active();
        window.handle_input(
            &editor.focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        let dragging = editor.dragging;
        if dragging.is_some() {
            let editor = self.editor.downgrade();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    let _ = editor.update(cx, |editor, cx| editor.drag(event, window, cx));
                }
            });
        }
        let gutter = Bounds::new(bounds.origin, size(layout.gutter, bounds.size.height));
        let text_left = gutter.right();
        let text_bounds =
            Bounds::from_corners(point(text_left, bounds.top()), bounds.bottom_right());
        let palette = layout.palette;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if layout.gutter > px(0.) {
                window.paint_quad(fill(gutter, palette.panel));
                let separator = Bounds::new(
                    point(text_left - px(1.), bounds.top()),
                    size(px(1.), bounds.size.height),
                );
                window.paint_quad(fill(separator, palette.border));
                if let Some(line) = layout.rows.get(layout.active_row) {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.left(), line.top),
                                size(bounds.size.width, layout.line_height),
                            ),
                            palette.hover,
                        ));
                }
            }
            window.with_content_mask(
                Some(ContentMask {
                    bounds: text_bounds,
                }),
                |window| {
                    if !layout.selection.is_empty() {
                        for selection in layout.selection_bounds(layout.selection.clone()) {
                            window.paint_quad(fill(
                                selection,
                                if focused {
                                    palette.selection
                                } else {
                                    palette.selected
                                },
                            ));
                        }
                    }
                    for line in &layout.rows {
                        let _ = line.shaped.paint(
                            point(layout.x, line.top),
                            layout.line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                    if focused && layout.selection.is_empty() {
                        if let Some(mut caret) = layout.caret {
                            let inset = if layout.gutter > px(0.) {
                                px(2.)
                            } else {
                                ((layout.line_height - px(16.)) * 0.5).max(px(1.))
                            };
                            caret.origin.y += inset;
                            caret.size.height = (caret.size.height - inset * 2usize).max(px(1.));
                            window.paint_quad(fill(caret, palette.accent));
                        }
                    }
                },
            );
            for line in &layout.rows {
                if let Some(number) = &line.number {
                    let _ = number.paint(
                        point(text_left - px(10.) - number.width(), line.top),
                        layout.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            if layout.gutter > px(0.) {
                for vertical in [true, false] {
                    if let Some((thumb, _)) = layout.thumb(vertical) {
                        let active = matches!(dragging, Some(MouseDrag::Scrollbar { vertical: direction, .. }) if vertical == direction);
                        window.paint_quad(fill(thumb, palette.muted.opacity(if active { 0.65 } else { 0.38 })).corner_radii(px(3.)));
                    }
                }
            }
        });
        self.editor.update(cx, |editor, cx| {
            let old_caret = editor.layout.as_ref().and_then(|layout| layout.caret);
            let moved_popup = editor.popup.is_some() && old_caret != layout.caret;
            editor.scroll = layout.scroll;
            editor.reveal_cursor = false;
            editor.layout = Some(layout);
            if moved_popup {
                cx.notify();
            }
        });
    }
}

fn display_text(raw: &str, masked: bool) -> (String, Vec<(usize, usize)>) {
    if !masked && !raw.contains('\t') {
        return (raw.to_owned(), Vec::new());
    }
    let mut display = String::new();
    let mut offsets = Vec::new();
    let mut column = 0;
    for (offset, grapheme) in raw.grapheme_indices(true) {
        offsets.push((offset, display.len()));
        if masked {
            display.push('•');
        } else if grapheme == "\t" {
            let spaces = TAB_WIDTH - column % TAB_WIDTH;
            display.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
            continue;
        } else {
            display.push_str(grapheme);
        }
        column += 1;
    }
    offsets.push((raw.len(), display.len()));
    (display, offsets)
}

fn display_offset(offsets: &[(usize, usize)], source: usize) -> usize {
    if offsets.is_empty() {
        return source;
    }
    let index = offsets
        .partition_point(|&(start, _)| start <= source)
        .saturating_sub(1);
    offsets[index].1
}

fn syntax_color(kind: SyntaxColor, p: Palette) -> Rgba {
    match kind {
        SyntaxColor::Text => p.text,
        SyntaxColor::Comment => p.muted,
        SyntaxColor::String => p.green,
        SyntaxColor::Number => p.blue,
        SyntaxColor::Keyword => p.accent_text,
        SyntaxColor::Type => p.yellow,
        SyntaxColor::Operator => p.secondary,
    }
}
