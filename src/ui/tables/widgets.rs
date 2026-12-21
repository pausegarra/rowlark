use gpui::{prelude::*, *};

use super::super::theme::Palette;

pub(super) fn mono() -> Font {
    font("Menlo")
}

pub(super) fn icon(name: &'static str, size: f32, color: Rgba) -> Svg {
    let name = if name == "rows" { "list-tree" } else { name };
    super::super::theme::icon(name, color, size)
}

#[derive(Clone, Copy)]
pub(super) enum Button {
    Secondary,
    Standard,
    Primary,
    Danger,
    Text,
    Tool,
    SelectedTool,
    Menu,
    Segment(bool),
}

pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    symbol: Option<&'static str>,
    variant: Button,
    disabled: bool,
    palette: Palette,
    callback: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let transparent = rgba(0);
    let is_tool = matches!(variant, Button::Tool | Button::SelectedTool);
    let (background, foreground, border, height) = match variant {
        Button::Secondary => (palette.input, palette.secondary, palette.strong, 29.),
        Button::Standard => (palette.input, palette.secondary, palette.strong, 34.),
        Button::Primary => (palette.primary, palette.accent_on, palette.primary, 34.),
        Button::Danger => (palette.red_bg, palette.red, palette.red, 34.),
        Button::Text | Button::Menu => (transparent, palette.secondary, transparent, 29.),
        Button::Tool => (transparent, palette.muted, transparent, 30.),
        Button::SelectedTool => (transparent, palette.accent_text, transparent, 30.),
        Button::Segment(true) => (palette.raised, palette.text, transparent, 25.),
        Button::Segment(false) => (transparent, palette.muted, transparent, 25.),
    };
    let hover = if matches!(variant, Button::Primary) {
        palette.accent
    } else {
        palette.hover
    };
    let glyph_color = if matches!(variant, Button::Segment(true)) {
        palette.accent
    } else {
        foreground
    };
    let menu = matches!(variant, Button::Menu);
    let button = div()
        .id(id)
        .role(match variant {
            Button::Segment(_) => Role::Tab,
            Button::Menu => Role::MenuItem,
            _ => Role::Button,
        })
        .aria_label(label.clone())
        .when(matches!(variant, Button::Segment(_)), |el| {
            el.aria_selected(matches!(variant, Button::Segment(true)))
        })
        .when(matches!(variant, Button::SelectedTool), |el| {
            el.aria_toggled(Toggled::True)
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .when(!menu, |el| el.justify_center())
        .when(menu, |el| el.w_full())
        .when(is_tool, |el| el.w(px(30.)))
        .when(!is_tool, |el| {
            el.px(px(if height == 34. { 12. } else { 8. }))
        })
        .h(px(height))
        .rounded(px(
            if matches!(variant, Button::Segment(_) | Button::Menu) {
                5.
            } else {
                7.
            },
        ))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_color(foreground)
        .text_size(px(if matches!(variant, Button::Segment(_)) {
            11.
        } else {
            12.
        }))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .when(disabled, |el| {
            el.opacity(0.5).aria_description("Unavailable")
        })
        .when(!disabled, |el| {
            el.cursor_pointer()
                .focusable()
                .tab_stop(true)
                .hover(move |el| el.bg(hover))
                .focus_visible(move |el| el.border_color(palette.accent))
                .on_click(callback)
        })
        .children(symbol.map(|name| {
            icon(
                name,
                if matches!(variant, Button::Segment(_)) {
                    14.
                } else {
                    15.
                },
                glyph_color,
            )
        }))
        .when(!is_tool, |el| el.child(label.clone()));
    if is_tool {
        tooltip(button, label, palette)
    } else {
        button
    }
}

pub(super) fn tooltip(
    node: Stateful<Div>,
    label: impl Into<SharedString>,
    palette: Palette,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    if label.is_empty() {
        return node;
    }
    node.tooltip(move |_, cx| {
        cx.new(|_| Tooltip {
            label: label.clone(),
            palette,
        })
        .into()
    })
}

struct Tooltip {
    label: SharedString,
    palette: Palette,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(400.))
            .overflow_hidden()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .border_1()
            .border_color(self.palette.strong)
            .shadow_md()
            .bg(self.palette.raised)
            .text_size(px(11.))
            .text_color(self.palette.text)
            .child(self.label.clone())
    }
}

pub(super) fn empty(
    symbol: &'static str,
    title: &str,
    description: Option<String>,
    palette: Palette,
) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .flex_col()
        .items_center()
        .justify_center()
        .text_center()
        .p(px(14.))
        .gap(px(4.))
        .child(
            div()
                .size(px(46.))
                .mb(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(palette.panel)
                .child(icon(symbol, 22., palette.accent)),
        )
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .children(description.map(|text| {
            div()
                .text_size(px(12.))
                .text_color(palette.muted)
                .child(text)
        }))
}

pub(super) fn segment(palette: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .p(px(2.))
        .border_1()
        .border_color(palette.border)
        .rounded(px(7.))
        .bg(palette.panel)
}

pub(super) fn warning(text: impl Into<SharedString>, palette: Palette, error: bool) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .p(px(8.))
        .rounded(px(6.))
        .bg(if error {
            palette.red_bg
        } else {
            palette.yellow_bg
        })
        .text_color(if error { palette.red } else { palette.yellow })
        .text_size(px(12.))
        .child(icon(
            "triangle-alert",
            16.,
            if error { palette.red } else { palette.yellow },
        ))
        .child(div().min_w_0().child(text.into()))
}

pub(super) fn dialog(
    id: &'static str,
    title: String,
    width: f32,
    body: Div,
    footer: Div,
    busy: bool,
    focus: &FocusHandle,
    palette: Palette,
    overlay_size: Size<Pixels>,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> Deferred {
    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .w(overlay_size.width)
                .h(overlay_size.height)
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .bg(rgba(0x110c1a8a))
                .child(
                    div()
                        .id(id)
                        .track_focus(focus)
                        .tab_group()
                        .flex()
                        .flex_col()
                        .w(px(width).min(overlay_size.width - px(28.)))
                        .max_h(overlay_size.height - px(36.))
                        .min_h_0()
                        .rounded(px(13.))
                        .overflow_hidden()
                        .bg(palette.raised)
                        .text_color(palette.text)
                        .shadow_lg()
                        .on_key_down(escape)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .px(px(15.))
                                .py(px(10.))
                                .border_b_1()
                                .border_color(palette.border)
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(button(
                                    "close-table-dialog",
                                    "Close",
                                    Some("x"),
                                    Button::Tool,
                                    busy,
                                    palette,
                                    close,
                                )),
                        )
                        .child(
                            div()
                                .id("table-dialog-content")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(body),
                        )
                        .child(footer),
                ),
        ),
    )
    .priority(4)
}

pub(super) fn dialog_body() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(9.))
        .p(px(15.))
        .text_size(px(12.))
}

pub(super) fn dialog_footer(palette: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .px(px(15.))
        .py(px(10.))
        .gap(px(6.))
        .border_t_1()
        .border_color(palette.border)
}

pub(super) fn titled_field(label: &'static str, field: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_1()
        .flex_col()
        .min_w_0()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .child(field)
}

pub(super) fn check(
    id: &'static str,
    label: &'static str,
    checked: bool,
    disabled: bool,
    palette: Palette,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label)
        .aria_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .rounded(px(4.))
        .px(px(2.))
        .when(disabled, |el| {
            el.opacity(0.5).aria_description("Unavailable")
        })
        .when(!disabled, |el| {
            el.cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus_visible(move |style| style.bg(palette.hover))
                .on_click(click)
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(14.))
                .rounded(px(3.))
                .border_1()
                .border_color(if checked {
                    palette.accent
                } else {
                    palette.strong
                })
                .bg(if checked {
                    palette.accent
                } else {
                    palette.input
                })
                .text_color(palette.accent_on)
                .text_size(px(11.))
                .when(checked, |el| el.child("✓")),
        )
        .child(label)
}
