use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub primary: Rgba,
    pub accent: Rgba,
    pub accent_on: Rgba,
    pub accent_text: Rgba,
    pub surface: Rgba,
    pub deep: Rgba,
    pub panel: Rgba,
    pub titlebar: Rgba,
    pub raised: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub selection: Rgba,
    pub input: Rgba,
    pub border: Rgba,
    pub strong: Rgba,
    pub text: Rgba,
    pub secondary: Rgba,
    pub muted: Rgba,
    pub green: Rgba,
    pub blue: Rgba,
    pub yellow: Rgba,
    pub red: Rgba,
    pub green_bg: Rgba,
    pub blue_bg: Rgba,
    pub yellow_bg: Rgba,
    pub red_bg: Rgba,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let color = |light, night| rgb(if dark { night } else { light });
        Self {
            dark,
            primary: color(0x7448a6, 0xc7a2ef),
            accent: color(0x6a4298, 0xc9a7f1),
            accent_on: color(0xffffff, 0x241735),
            accent_text: color(0x5b3488, 0xdfc7fa),
            surface: color(0xfaf9fc, 0x19171e),
            deep: color(0xf5f2f8, 0x16141b),
            panel: color(0xf1eef5, 0x201d26),
            titlebar: color(0xeeeaf2, 0x24202b),
            raised: color(0xffffff, 0x292431),
            hover: color(0xeee9f4, 0x292433),
            selected: color(0xe8def6, 0x342a45),
            selection: color(0xdac6f5, 0x49365f),
            input: color(0xfaf8fc, 0x27222f),
            border: color(0xdfd9e7, 0x322c3b),
            strong: color(0xd3cada, 0x493e54),
            text: color(0x231d2b, 0xf1edf6),
            secondary: color(0x51485e, 0xc9c0d3),
            muted: color(0x64596f, 0xa99db5),
            green: color(0x256548, 0x9bd4b2),
            blue: color(0x365383, 0xadcbfc),
            yellow: color(0x765520, 0xe0bc79),
            red: color(0x943d59, 0xe5a5ba),
            green_bg: color(0xe0efe8, 0x243a32),
            blue_bg: color(0xe3eaf9, 0x29364e),
            yellow_bg: color(0xf3ead7, 0x3c3323),
            red_bg: color(0xf7e4ea, 0x422b38),
        }
    }
}

pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: Palette,
    primary: bool,
) -> Stateful<Div> {
    let label = label.into();
    let (background, foreground, border, hover) = if primary {
        (p.primary, p.accent_on, p.primary, p.accent)
    } else {
        (p.input, p.secondary, p.strong, p.hover)
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(34.))
        .px(px(12.))
        .rounded(px(7.))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_color(foreground)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(label.clone())
        .hover(move |style| style.bg(hover))
        .focus_visible(move |style| style.border_color(p.primary))
        .child(label)
}

pub(super) fn empty(title: &str, description: &str, p: Palette) -> Div {
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_center()
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(div().text_color(p.muted).child(description.to_owned()))
}

pub(super) fn notice(message: impl Into<SharedString>, p: Palette, error: bool) -> Div {
    div()
        .rounded(px(6.))
        .px(px(10.))
        .py(px(8.))
        .bg(if error { p.red_bg } else { p.panel })
        .text_color(if error { p.red } else { p.secondary })
        .child(message.into())
}

pub(super) fn icon(name: &'static str, color: Rgba, size: f32) -> Svg {
    svg()
        .path(format!("{name}.svg"))
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}
