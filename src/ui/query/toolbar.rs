use gpui::{prelude::*, *};

use super::{Palette, SqlEditor, language::SqlDialect};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum QueryStage {
    #[default]
    Idle,
    Estimating,
    Running,
    Cancelling,
}

pub struct QueryHeader {
    pub name: String,
    pub detail: String,
    pub environment: String,
    pub production: bool,
    pub dialect: SqlDialect,
    pub online: bool,
    pub has_sql: bool,
    pub stage: QueryStage,
    pub location: Option<Entity<SqlEditor>>,
}

type QueryAction<V> = fn(&mut V, &mut Window, &mut Context<V>);

pub struct QueryCallbacks<V> {
    pub format: QueryAction<V>,
    pub save: QueryAction<V>,
    pub run: QueryAction<V>,
    pub cancel: QueryAction<V>,
    pub connect: QueryAction<V>,
}

pub fn query_header<V: 'static>(
    details: QueryHeader,
    callbacks: QueryCallbacks<V>,
    p: Palette,
    cx: &mut Context<V>,
) -> Div {
    let (engine, engine_color) = match details.dialect {
        SqlDialect::Postgres => (Icon::Database, p.blue),
        SqlDialect::Mysql => (Icon::Server, p.yellow),
        SqlDialect::Sqlite => (Icon::Database, p.green),
        SqlDialect::BigQuery => (Icon::Cloud, p.accent),
    };
    let locations = details.location.map(|input| {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .text_size(px(10.))
            .text_color(p.muted)
            .child("Location")
            .child(div().w(px(120.)).h(px(28.)).child(input))
    });
    let run = match details.stage {
        QueryStage::Running | QueryStage::Cancelling => {
            let cancelling = details.stage == QueryStage::Cancelling;
            control(
                "query-cancel",
                if cancelling { "Canceling…" } else { "Cancel" },
                Some(Icon::Stop),
                ButtonStyle::Danger,
                cancelling,
                p,
            )
            .when(!cancelling, |button| {
                button.on_click(
                    cx.listener(move |view, _, window, cx| (callbacks.cancel)(view, window, cx)),
                )
            })
        }
        QueryStage::Idle | QueryStage::Estimating => {
            let estimating = details.stage == QueryStage::Estimating;
            let enabled = details.has_sql && details.online && !estimating;
            control(
                "query-run",
                if estimating { "Estimating…" } else { "Run" },
                Some(if estimating { Icon::Spinner } else { Icon::Run }),
                ButtonStyle::Primary,
                !enabled,
                p,
            )
            .aria_keyshortcuts("Meta+Enter Control+Enter")
            .child(div().font_family("Menlo").text_size(px(10.)).child("⌘ ↵"))
            .when(enabled, |button| {
                button.on_click(
                    cx.listener(move |view, _, window, cx| (callbacks.run)(view, window, cx)),
                )
            })
        }
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .border_b_1()
                .border_color(p.border)
                .bg(p.deep)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .child(icon(engine, engine_color, 17.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(12.))
                                        .child(details.name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.))
                                        .text_color(p.muted)
                                        .child(details.detail),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .rounded(px(5.))
                        .px(px(5.))
                        .py(px(2.))
                        .text_color(if details.production { p.red } else { p.muted })
                        .bg(if details.production {
                            p.red_bg
                        } else {
                            p.hover
                        })
                        .child(details.environment),
                )
                .children(locations)
                .child(div().flex_1())
                .child(
                    control(
                        "query-format",
                        "Format",
                        Some(Icon::Format),
                        ButtonStyle::Text,
                        !details.has_sql,
                        p,
                    )
                    .when(details.has_sql, |button| {
                        button.on_click(cx.listener(move |view, _, window, cx| {
                            (callbacks.format)(view, window, cx)
                        }))
                    }),
                )
                .child(
                    control(
                        "query-save",
                        "Save SQL",
                        Some(Icon::Bookmark),
                        ButtonStyle::Small,
                        !details.has_sql,
                        p,
                    )
                    .when(details.has_sql, |button| {
                        button.on_click(cx.listener(move |view, _, window, cx| {
                            (callbacks.save)(view, window, cx)
                        }))
                    }),
                )
                .child(run),
        )
        .when(!details.online, |view| {
            view.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(9.))
                    .py(px(8.))
                    .bg(p.hover)
                    .text_color(p.secondary)
                    .text_size(px(12.))
                    .child(icon(Icon::Terminal, p.secondary, 15.))
                    .child("Connection closed.")
                    .child(
                        control(
                            "query-connect",
                            "Connect",
                            None,
                            ButtonStyle::Small,
                            false,
                            p,
                        )
                        .on_click(cx.listener(
                            move |view, _, window, cx| (callbacks.connect)(view, window, cx),
                        )),
                    ),
            )
        })
}

#[derive(Clone, Copy)]
enum ButtonStyle {
    Text,
    Small,
    Primary,
    Danger,
}

fn control(
    id: &'static str,
    text: &'static str,
    symbol: Option<Icon>,
    style: ButtonStyle,
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    let (background, foreground, border, hover) = match style {
        ButtonStyle::Text => (
            transparent_black(),
            p.secondary,
            transparent_black(),
            p.hover,
        ),
        ButtonStyle::Small => (p.input.into(), p.secondary, p.strong.into(), p.hover),
        ButtonStyle::Primary => (p.primary.into(), p.accent_on, p.primary.into(), p.accent),
        ButtonStyle::Danger => (p.red_bg.into(), p.red, p.red.into(), p.hover),
    };
    let small = matches!(style, ButtonStyle::Small | ButtonStyle::Text);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(text)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(if small { 29. } else { 34. }))
        .px(px(if small { 8. } else { 12. }))
        .rounded(px(7.))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_color(foreground)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .when(disabled, |button| button.opacity(0.5))
        .when(!disabled, |button| {
            button
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .focus_visible(move |style| style.border_color(p.primary))
        })
        .children(symbol.map(|symbol| icon(symbol, foreground, 15.)))
        .child(text)
}

#[derive(Clone, Copy)]
enum Icon {
    Database,
    Server,
    Cloud,
    Format,
    Bookmark,
    Run,
    Stop,
    Spinner,
    Terminal,
}

fn icon(icon: Icon, color: Rgba, edge: f32) -> impl IntoElement {
    let name = match icon {
        Icon::Database => "database",
        Icon::Server => "server",
        Icon::Cloud => "cloud",
        Icon::Format => "braces",
        Icon::Bookmark => "bookmark",
        Icon::Run => "play",
        Icon::Stop => "square",
        Icon::Spinner => "loader-circle",
        Icon::Terminal => "square-terminal",
    };
    super::super::theme::icon(name, color, edge)
}
