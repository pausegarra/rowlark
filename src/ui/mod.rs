mod admin;
mod connection;
pub(crate) mod icons;
mod pg_explorer;
pub(crate) mod query;
mod query_flow;
mod tables;
pub(crate) mod theme;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use gpui::{prelude::*, *};
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::{
    context::workspace::{
        domain::{Engine, Namespace, Object, Profile, connection_target},
        infrastructure::desktop::Desktop,
    },
    preferences::{Preferences, QueryRecord, Tab, Theme, WindowPosition},
};
use query::{SqlEditor, SqlEditorEvent};
use query_flow::QueryView;
use tables::{TableEvent, TablePane};
use theme::{Palette, button, empty, icon, notice};

pub const BRAND: &[u8] = include_bytes!("../../assets/rowlark.png");

actions!(
    rowlark,
    [
        Search,
        NewConnection,
        NewQuery,
        CloseTab,
        CloseWindow,
        Dismiss,
        Quit,
        NextField,
        PreviousField
    ]
);

pub fn key_bindings(cx: &mut App) {
    query::register_key_bindings(cx);
    cx.bind_keys([
        KeyBinding::new("cmd-k", Search, None),
        KeyBinding::new("ctrl-k", Search, None),
        KeyBinding::new("cmd-shift-n", NewConnection, None),
        KeyBinding::new("ctrl-shift-n", NewConnection, None),
        KeyBinding::new("cmd-t", NewQuery, None),
        KeyBinding::new("ctrl-t", NewQuery, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("escape", Dismiss, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("tab", NextField, None),
        KeyBinding::new("shift-tab", PreviousField, None),
    ]);
}

#[derive(Default)]
enum CatalogEntry {
    #[default]
    Loading,
    Ready(Vec<Object>),
    Failed(String),
}

enum Connection {
    Loading,
    Online(Vec<Namespace>),
    Closing,
    Failed(String),
}

#[derive(Clone)]
enum Dialog {
    Admin,
    Connection,
    Manage(Profile),
    Delete(Profile),
    Settings,
    Library { saved: bool },
    SaveSql { tab: String },
    ConfirmSql { tab: String },
}

pub struct Rowlark {
    // Drop subscriptions before their entities and the runtime.
    _subscriptions: Vec<Subscription>,
    desktop: Arc<Desktop>,
    runtime: Handle,
    folder: PathBuf,
    prefs: Preferences,
    palette: Palette,
    profiles: Vec<Profile>,
    profiles_loaded: bool,
    state_error: Option<String>,
    profile_error: Option<String>,
    connections: HashMap<String, Connection>,
    connection_generation: HashMap<String, Uuid>,
    catalog: HashMap<(String, String), CatalogEntry>,
    columns: HashMap<(String, String, String), Option<Vec<String>>>,
    expanded: HashSet<String>,
    expanded_namespaces: HashSet<(String, String)>,
    connection_focus: String,
    table_views: HashMap<String, Entity<TablePane>>,
    query_views: HashMap<String, QueryView>,
    search: Entity<SqlEditor>,
    search_text: String,
    explorer_drag: Option<(Pixels, f32)>,
    root_focus: FocusHandle,
    resize_focus: FocusHandle,
    dialog_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    saved_title: Entity<SqlEditor>,
    dialog: Option<Dialog>,
    admin: Option<admin::Admin>,
    pg_explorers: HashMap<String, pg_explorer::PgExplorer>,
    pg_menu: Option<pg_explorer::ItemMenu>,
    connection_form: Option<connection::ConnectionForm>,
    dialog_error: Option<String>,
    dialog_busy: bool,
    toast: Option<String>,
    toast_task: Option<Task<()>>,
    save_task: Option<Task<()>>,
    quitting: bool,
    logo: Arc<Image>,
}

impl Rowlark {
    pub fn new(
        desktop: Arc<Desktop>,
        runtime: Handle,
        folder: PathBuf,
        prefs: Result<Preferences, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (prefs, state_error) = match prefs {
            Ok(prefs) => (prefs, None),
            Err(error) => (
                Preferences::default(),
                Some(format!(
                    "Could not restore the previous workspace. Restart Rowlark to retry. {error}"
                )),
            ),
        };
        let palette = Self::palette_for(prefs.theme, window);
        let search = cx.new(|cx| {
            let mut field = SqlEditor::field(String::new(), "Search objects…", false, cx);
            field.set_inline(true, cx);
            field
        });
        let saved_title = cx.new(|cx| SqlEditor::field(String::new(), "Query name", false, cx));
        let root_focus = cx.focus_handle();
        root_focus.focus(window, cx);
        window.on_window_should_close(cx, |_, cx| {
            cx.hide();
            false
        });
        let mut last_window_size = window.viewport_size();
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if let SqlEditorEvent::Changed(value) = event {
                    this.search_text = value.clone();
                    cx.notify();
                }
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                this.refresh_palette(window, cx)
            }),
            cx.observe_window_bounds(window, move |this, window, cx| {
                if window.is_fullscreen() || window.is_simple_fullscreen() {
                    return;
                }
                let size = window.viewport_size();
                let resized = size != last_window_size;
                let moved = this.update_window_position(window, cx);
                if resized {
                    last_window_size = size;
                    this.prefs.window_size = Some(size);
                }
                if resized || moved {
                    this.persist(cx);
                }
            }),
            cx.observe_window_display(window, |this, window, cx| {
                if this.update_window_position(window, cx) {
                    this.persist(cx);
                }
            }),
            cx.on_app_quit(|this, _| {
                this.save_task.take();
                if this.state_error.is_none()
                    && let Err(error) = this.prefs.save(&this.folder)
                {
                    eprintln!("Could not save the workspace: {error}");
                }
                std::future::ready(())
            }),
        ];
        let mut this = Self {
            _subscriptions: subscriptions,
            desktop,
            runtime,
            folder,
            prefs,
            palette,
            profiles: Vec::new(),
            profiles_loaded: false,
            state_error,
            profile_error: None,
            connections: HashMap::new(),
            connection_generation: HashMap::new(),
            catalog: HashMap::new(),
            columns: HashMap::new(),
            expanded: HashSet::new(),
            expanded_namespaces: HashSet::new(),
            connection_focus: String::new(),
            table_views: HashMap::new(),
            query_views: HashMap::new(),
            search,
            search_text: String::new(),
            explorer_drag: None,
            resize_focus: cx.focus_handle(),
            root_focus,
            dialog_focus: cx.focus_handle(),
            previous_focus: None,
            saved_title,
            dialog: None,
            admin: None,
            pg_explorers: HashMap::new(),
            pg_menu: None,
            connection_form: None,
            dialog_busy: false,
            dialog_error: None,
            toast: None,
            toast_task: None,
            save_task: None,
            quitting: false,
            logo: Arc::new(Image::from_bytes(ImageFormat::Png, BRAND.to_vec())),
        };
        this.refresh_palette(window, cx);
        this.load_profiles(cx);
        this
    }

    fn update_window_position(&mut self, window: &Window, cx: &App) -> bool {
        if window.is_fullscreen() || window.is_simple_fullscreen() {
            return false;
        }
        let Some(display) = window.display(cx).and_then(|display| display.uuid().ok()) else {
            return false;
        };
        let position = Some(WindowPosition {
            display,
            origin: window.bounds().origin,
        });
        if self.prefs.window_position == position {
            return false;
        }
        self.prefs.window_position = position;
        true
    }

    fn palette_for(theme: Theme, window: &Window) -> Palette {
        Palette::new(match theme {
            Theme::Light => false,
            Theme::Dark => true,
            Theme::System => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        })
    }

    fn refresh_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = Self::palette_for(self.prefs.theme, window);
        self.palette = p;
        for editor in [&self.search, &self.saved_title] {
            editor.update(cx, |editor, cx| editor.set_palette(p, cx));
        }
        if let Some(form) = &self.connection_form {
            form.set_palette(p, cx);
        }
        if let Some(form) = &self.admin {
            form.set_palette(p, cx);
        }
        for pane in self.table_views.values() {
            pane.update(cx, |pane, cx| pane.set_palette(p, cx));
        }
        for pane in self.query_views.values_mut() {
            pane.set_palette(p, cx);
        }
        cx.notify();
    }

    fn load_profiles(&self, cx: &mut Context<Self>) {
        let workspace = self.desktop.workspace.clone();
        let task = self.runtime.spawn(async move { workspace.list().await });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update(cx, |this, cx| {
                this.profiles_loaded = true;
                match result {
                    Ok(mut profiles) => {
                        profiles.sort_by_key(|profile| {
                            (!profile.favorite, profile.name.to_lowercase())
                        });
                        this.profiles = profiles;
                        this.prefs.tabs.retain(|tab| {
                            this.profiles.iter().any(|profile| {
                                profile.id == connection_target(tab.connection_id()).0
                            })
                        });
                        this.ensure_visible_tab();
                        let active = this.active().map(|tab| tab.connection_id().to_owned());
                        if let Some(id) = active {
                            this.connection_focus = id.clone();
                            this.ensure_connection(id, cx);
                        }
                    }
                    Err(error) => this.profile_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        if self.state_error.is_some() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = entity.update(cx, |this, cx| {
                if let Err(error) = this.prefs.save(&this.folder) {
                    this.notify(format!("Could not save the workspace. {error}"), cx);
                }
            });
        }));
    }

    fn notify(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(message.into());
        self.toast_task = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3500))
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn quit(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        let workspace = self.desktop.workspace.clone();
        let task = self
            .runtime
            .spawn(async move { workspace.shutdown().await });
        cx.spawn(async move |_, cx| {
            let _ = task.await;
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    }

    fn active(&self) -> Option<&Tab> {
        self.prefs
            .tabs
            .iter()
            .find(|tab| tab.id() == self.prefs.active)
    }

    fn base_profile(&self, id: &str) -> Option<&Profile> {
        let (root, database) = connection_target(id);
        self.profiles
            .iter()
            .find(|profile| profile.id == root && (database.is_none() || profile.postgres_server()))
    }

    fn profile(&self, id: &str) -> Option<Profile> {
        let mut profile = self.base_profile(id)?.clone();
        if let (_, Some(name)) = connection_target(id) {
            profile.id = id.to_owned();
            profile.database = name.to_owned();
        }
        Some(profile)
    }

    fn ensure_visible_tab(&mut self) {
        if self
            .active()
            .is_none_or(|tab| self.base_profile(tab.connection_id()).is_none())
        {
            self.prefs.active = self
                .prefs
                .tabs
                .iter()
                .find(|tab| self.base_profile(tab.connection_id()).is_some())
                .map_or_else(String::new, |tab| tab.id().to_owned());
        }
    }

    fn online(&self, id: &str) -> bool {
        matches!(self.connections.get(id), Some(Connection::Online(_)))
    }

    fn ensure_connection(&mut self, id: String, cx: &mut Context<Self>) {
        if self.base_profile(&id).is_none()
            || matches!(
                self.connections.get(&id),
                Some(Connection::Loading | Connection::Online(_) | Connection::Closing)
            )
        {
            return;
        }
        let (root, database) = connection_target(&id);
        if database.is_some() {
            self.expanded.insert(root.to_owned());
            if !self.online(root) {
                self.ensure_connection(root.to_owned(), cx);
                return;
            }
        }
        self.connections.insert(id.clone(), Connection::Loading);
        let generation = Uuid::new_v4();
        self.connection_generation.insert(id.clone(), generation);
        self.expanded.insert(id.clone());
        let workspace = self.desktop.workspace.clone();
        let profile_id = id.clone();
        let task = self
            .runtime
            .spawn(async move { workspace.connect(&profile_id).await });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update(cx, |this, cx| {
                if this.connection_generation.get(&id) != Some(&generation) {
                    return;
                }
                let state = match result {
                    Ok(namespaces) => Connection::Online(namespaces),
                    Err(error) => Connection::Failed(error),
                };
                this.connections.insert(id.clone(), state);
                if this.online(&id)
                    && connection_target(&id).1.is_none()
                    && let Some(profile) = this.base_profile(&id)
                    && profile.engine == Engine::Postgres
                    && (!profile.postgres_server()
                        || this.pg_explorers.get(&id).is_some_and(|pg| pg.users))
                {
                    this.load_pg_explorer(id.clone(), cx);
                }
                if this.online(&id)
                    && let Some(active) = this.active().map(|tab| tab.connection_id().to_owned())
                    && active != id
                    && connection_target(&active).0 == id
                {
                    this.ensure_connection(active, cx);
                }
                this.refresh_query_catalog(&id, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_namespace(&mut self, id: String, namespace: Namespace, cx: &mut Context<Self>) {
        let key = (id.clone(), namespace.name.clone());
        if !self.online(&id)
            || matches!(
                self.catalog.get(&key),
                Some(CatalogEntry::Loading | CatalogEntry::Ready(_))
            )
        {
            return;
        }
        let generation = self.connection_generation.get(&id).copied();
        self.catalog.insert(key.clone(), CatalogEntry::Loading);
        let workspace = self.desktop.workspace.clone();
        let task = self
            .runtime
            .spawn(async move { workspace.objects(&id, &namespace).await });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update(cx, |this, cx| {
                if this.connection_generation.get(&key.0).copied() != generation
                    || !this.online(&key.0)
                {
                    return;
                }
                let entry = match result {
                    Ok(objects) => CatalogEntry::Ready(objects),
                    Err(error) => CatalogEntry::Failed(error),
                };
                this.catalog.insert(key.clone(), entry);
                this.refresh_query_catalog(&key.0, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn clear_connection(&mut self, root: &str) {
        self.pg_explorers.remove(root);
        self.pg_menu = None;
        let keep = |id: &String| connection_target(id).0 != root;
        self.connection_generation.retain(|id, _| keep(id));
        self.connections.retain(|id, _| keep(id));
        self.catalog.retain(|(id, _), _| keep(id));
        self.columns.retain(|(id, _, _), _| keep(id));
        self.expanded.retain(keep);
        self.expanded_namespaces.retain(|(id, _)| keep(id));
    }

    fn disconnect(&mut self, id: String, cx: &mut Context<Self>) {
        if matches!(self.connections.get(&id), Some(Connection::Closing)) {
            return;
        }
        self.clear_connection(&id);
        self.connections.insert(id.clone(), Connection::Closing);
        let workspace = self.desktop.workspace.clone();
        let connection = id.clone();
        let task = self
            .runtime
            .spawn(async move { workspace.disconnect(&connection).await });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update(cx, |this, cx| {
                if !matches!(this.connections.get(&id), Some(Connection::Closing)) {
                    return;
                }
                this.connections.remove(&id);
                this.refresh_query_catalog(&id, cx);
                if let Err(error) = result {
                    this.notify(error, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.prefs.active = id;
        self.ensure_visible_tab();
        if let Some(connection) = self.active().map(|tab| tab.connection_id().to_owned()) {
            self.connection_focus = connection.clone();
            if !self.connections.contains_key(&connection) {
                self.ensure_connection(connection, cx);
            }
        }
        self.persist(cx);
        cx.notify();
    }

    fn open_table(&mut self, connection: String, object: Object, cx: &mut Context<Self>) {
        let existing = self.prefs.tabs.iter().find_map(|tab| match tab {
            Tab::Table {
                id,
                connection_id,
                object: current,
            } if connection_id == &connection
                && current.name == object.name
                && current.namespace == object.namespace =>
            {
                Some(id.clone())
            }
            _ => None,
        });
        let id = existing.unwrap_or_else(|| {
            let id = Uuid::new_v4().to_string();
            self.prefs.tabs.push(Tab::Table {
                id: id.clone(),
                connection_id: connection,
                object,
            });
            id
        });
        self.select_tab(id, cx);
    }

    fn open_query(
        &mut self,
        preferred: Option<String>,
        initial: Option<(String, String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let profile = preferred
            .as_deref()
            .and_then(|id| self.profile(id))
            .or_else(|| self.profile(&self.connection_focus))
            .or_else(|| {
                self.active()
                    .and_then(|tab| self.profile(tab.connection_id()))
            })
            .or_else(|| self.profiles.first().cloned());
        let Some(profile) = profile else {
            self.open_connection(None, window, cx);
            return;
        };
        if profile.postgres_server() {
            self.prefs.explorer = true;
            self.expanded.insert(profile.id.clone());
            self.ensure_connection(profile.id, cx);
            self.notify("Select a database in the explorer first.", cx);
            return;
        }
        let connection_id = profile.id.clone();
        let id = Uuid::new_v4().to_string();
        let (title, sql, location) =
            initial.unwrap_or_else(|| ("Query".into(), String::new(), None));
        self.prefs.tabs.push(Tab::Query {
            id: id.clone(),
            connection_id,
            title,
            sql,
            location,
        });
        self.select_tab(id, cx);
    }

    fn tab_busy(&self, id: &str, cx: &App) -> bool {
        self.table_views
            .get(id)
            .is_some_and(|pane| pane.read(cx).is_busy() || pane.read(cx).has_dialog())
            || self.query_views.get(id).is_some_and(QueryView::busy)
    }

    fn close_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.tab_busy(id, cx) {
            return;
        }
        if let Some(index) = self.prefs.tabs.iter().position(|tab| tab.id() == id) {
            self.prefs.tabs.remove(index);
            self.query_views.remove(id);
            self.table_views.remove(id);
            if self.prefs.active == id {
                let active = self
                    .prefs
                    .tabs
                    .get(index)
                    .or_else(|| self.prefs.tabs.last())
                    .map(|tab| tab.id().to_owned())
                    .unwrap_or_default();
                self.select_tab(active, cx);
            }
            self.persist(cx);
            cx.notify();
        }
    }

    fn blocked(&self, cx: &App) -> bool {
        self.dialog.is_some()
            || self
                .table_views
                .get(&self.prefs.active)
                .is_some_and(|pane| pane.read(cx).has_dialog())
    }

    fn show_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_none() {
            self.previous_focus = window.focused(cx);
        }
        self.pg_menu = None;
        self.dialog = Some(dialog);
        self.dialog_error = None;
        self.dialog_focus.focus(window, cx);
        cx.notify();
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_busy {
            return;
        }
        if let Some(Dialog::ConfirmSql { tab }) = &self.dialog
            && let Some(query) = self.query_views.get_mut(tab)
        {
            query.confirmation = None;
        }
        self.dialog = None;
        self.admin = None;
        self.connection_form = None;
        self.dialog_error = None;
        self.previous_focus
            .take()
            .unwrap_or_else(|| self.root_focus.clone())
            .focus(window, cx);
        cx.notify();
    }

    fn set_theme(&mut self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.theme = theme;
        self.refresh_palette(window, cx);
        self.persist(cx);
    }

    fn width(&self, viewport: f32) -> f32 {
        let default = if viewport <= 780. {
            190.
        } else if viewport <= 950. {
            210.
        } else {
            244.
        };
        let width = self
            .prefs
            .sidebar_widths
            .get("explorer")
            .copied()
            .unwrap_or(default);
        width.clamp(
            175.,
            640_f32
                .min(viewport * 0.6)
                .min((viewport - 500.).max(175.))
                .max(175.),
        )
    }

    fn titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let tool = |id, name, label| {
            button(id, "", p, false)
                .size(px(30.))
                .px_0()
                .border_color(p.titlebar)
                .bg(p.titlebar)
                .aria_label(label)
                .child(icon(name, p.muted, 17.))
        };
        let logo = self.logo.clone();
        div()
            .flex()
            .items_center()
            .h(px(54.))
            .flex_shrink_0()
            .bg(p.titlebar)
            .pl(px(91.))
            .pr(px(15.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |event, window, cx| {
                        if event.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                        cx.stop_propagation();
                    })
                    .child(img(logo).size(px(29.)))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Rowlark"),
                    ),
            )
            .child(div().h(px(20.)).w(px(1.)).bg(p.border))
            .child(
                tool(
                    "explorer-toggle",
                    "panel-left",
                    if self.prefs.explorer {
                        "Hide explorer"
                    } else {
                        "Show explorer"
                    },
                )
                .aria_toggled(if self.prefs.explorer {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.explorer = !this.prefs.explorer;
                    this.persist(cx);
                    cx.notify();
                })),
            )
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .on_mouse_down(MouseButton::Left, |event, window, _| {
                        if event.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    }),
            )
            .child(
                tool("saved-queries", "bookmark", "Saved queries").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.show_dialog(Dialog::Library { saved: true }, window, cx);
                    },
                )),
            )
            .child(
                tool("sql-history", "history", "SQL history").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.show_dialog(Dialog::Library { saved: false }, window, cx);
                    },
                )),
            )
            .child(
                tool("settings", "settings-2", "Settings").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.show_dialog(Dialog::Settings, window, cx);
                    },
                )),
            )
            .child(div().h(px(20.)).w(px(1.)).bg(p.border))
            .child(
                button("new-query", "", p, false)
                    .gap(px(7.))
                    .aria_label("New query")
                    .child(icon("square-terminal", p.accent, 15.))
                    .child("New query")
                    .child(div().text_size(px(10.)).text_color(p.muted).child("⌘ T"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.blocked(cx) {
                            this.open_query(None, None, window, cx);
                        }
                    })),
            )
    }

    fn matches_catalog(&self, id: &str, token: &str) -> bool {
        let Some(Connection::Online(namespaces)) = self.connections.get(id) else {
            return false;
        };
        namespaces.iter().any(|ns| ns.name.to_lowercase().contains(token)
            || matches!(self.catalog.get(&(id.to_owned(), ns.name.clone())),
                Some(CatalogEntry::Ready(objects)) if objects.iter().any(|object| object.name.to_lowercase().contains(token))))
    }

    fn schema_tree(
        &self,
        mut tree: Stateful<Div>,
        id: &str,
        namespaces: &[Namespace],
        token: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let indent = if self
            .base_profile(id)
            .is_some_and(|p| p.engine == Engine::Postgres)
        {
            28.
        } else {
            14.
        };
        let matches = |s: &str| s.to_lowercase().contains(token);
        for namespace in namespaces {
            let key = (id.to_owned(), namespace.name.clone());
            let entry = self.catalog.get(&key);
            let items = match entry {
                Some(CatalogEntry::Ready(objects)) => objects
                    .iter()
                    .filter(|object| matches(&namespace.name) || matches(&object.name))
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            if !matches(&namespace.name)
                && items.is_empty()
                && matches!(entry, Some(CatalogEntry::Ready(_)))
            {
                continue;
            }
            let open =
                self.expanded_namespaces.contains(&key) || (!token.is_empty() && !items.is_empty());
            let selection = namespace.clone();
            let select_key = key.clone();
            let ns_name = namespace.name.clone();
            tree = tree.child(
                div()
                    .id(SharedString::from(format!("namespace:{id}:{ns_name}")))
                    .ml(px(indent))
                    .h(px(30.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .hover(move |d| d.bg(p.hover))
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        p.muted,
                        13.,
                    ))
                    .child(icon(
                        if open { "folder-open" } else { "folder-closed" },
                        p.muted,
                        15.,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_ellipsis()
                            .child(ns_name.clone()),
                    )
                    .when_some(namespace.location.clone(), |d, location| {
                        d.child(div().text_size(px(9.)).text_color(p.muted).child(location))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.connection_focus = select_key.0.clone();
                        if this.expanded_namespaces.insert(select_key.clone()) {
                            this.load_namespace(select_key.0.clone(), selection.clone(), cx);
                        } else {
                            this.expanded_namespaces.remove(&select_key);
                        }
                        cx.notify();
                    })),
            );
            if !open {
                continue;
            }
            match entry {
                Some(CatalogEntry::Loading) => {
                    tree = tree.child(tree_message("Loading tables…", false, p))
                }
                Some(CatalogEntry::Failed(error)) => {
                    tree = tree.child(tree_message(error, true, p))
                }
                Some(CatalogEntry::Ready(_)) if items.is_empty() => {
                    tree = tree.child(tree_message(
                        if token.is_empty() {
                            "No tables or views"
                        } else {
                            "No matches"
                        },
                        false,
                        p,
                    ))
                }
                _ => {}
            }
            for object in items {
                let active = matches!(self.active(), Some(Tab::Table { connection_id, object: current, .. })
                        if connection_id == id && object.name == current.name && object.namespace == current.namespace);
                let selected_object = object.clone();
                let selected_profile = id.to_owned();
                tree = tree.child(
                    div()
                        .id(SharedString::from(format!(
                            "object:{id}:{ns_name}:{}",
                            object.name
                        )))
                        .ml(px(indent + 14.))
                        .px(px(6.))
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(6.))
                        .when(active, |d| d.bg(p.selected).text_color(p.accent_text))
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .hover(move |d| d.bg(if active { p.selected } else { p.hover }))
                        .child(icon(
                            if object.kind.contains("view") {
                                "layers-3"
                            } else {
                                "table-2"
                            },
                            if active { p.accent } else { p.muted },
                            14.,
                        ))
                        .child(div().min_w_0().text_ellipsis().child(object.name.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_table(selected_profile.clone(), selected_object.clone(), cx);
                        })),
                );
            }
        }
        tree
    }

    fn explorer(&self, viewport: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let width = self.width(viewport);
        let token = self.search_text.trim().to_lowercase();
        let matches = |s: &str| s.to_lowercase().contains(&token);
        let mut tree = div()
            .id("explorer-tree")
            .flex_1()
            .overflow_y_scroll()
            .px(px(7.));
        for profile in &self.profiles {
            let id = &profile.id;
            let state = self.connections.get(id);
            let namespaces = match state {
                Some(Connection::Online(namespaces)) => namespaces.as_slice(),
                _ => &[],
            };
            let matching_children = !token.is_empty()
                && if profile.engine == Engine::Postgres {
                    self.pg_matches(profile, namespaces, &token)
                } else {
                    self.matches_catalog(id, &token)
                };
            if !matches(&profile.name)
                && !matches(engine_name(profile.engine))
                && !matching_children
            {
                continue;
            }
            let expanded = self.expanded.contains(id) || matching_children;
            let state_color = match state {
                Some(Connection::Online(_)) => p.green,
                Some(Connection::Failed(_)) => p.red,
                Some(Connection::Loading | Connection::Closing) => p.yellow,
                None => p.muted,
            };
            let chosen = profile.clone();
            let connect_id = id.clone();
            tree = tree.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(43.))
                    .gap(px(3.))
                    .rounded(px(7.))
                    .when(self.connection_focus == *id, |d| d.bg(p.deep))
                    .child(
                        div()
                            .id(SharedString::from(format!("connection:{}", id.clone())))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .h_full()
                            .px(px(6.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .focusable()
                            .tab_stop(true)
                            .hover(move |d| d.bg(p.hover))
                            .aria_label(profile.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.connection_focus = connect_id.clone();
                                if this.online(&connect_id)
                                    && !this.expanded.insert(connect_id.clone())
                                {
                                    this.expanded.remove(&connect_id);
                                } else {
                                    this.ensure_connection(connect_id.clone(), cx);
                                }
                                cx.notify();
                            }))
                            .child(icon(
                                if expanded {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                p.muted,
                                13.,
                            ))
                            .child(engine_badge(profile.engine, p))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_ellipsis()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(profile.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_ellipsis()
                                            .text_size(px(10.))
                                            .text_color(p.muted)
                                            .child(format!(
                                                "{} · {}",
                                                engine_name(profile.engine),
                                                title_case(&profile.environment)
                                            )),
                                    ),
                            )
                            .when(profile.favorite, |d| d.child(icon("star", p.yellow, 12.)))
                            .child(
                                div()
                                    .size(px(7.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(state_color),
                            ),
                    )
                    .child(
                        button(SharedString::from(format!("manage:{id}")), "", p, false)
                            .child(icon("ellipsis", p.muted, 14.))
                            .h(px(25.))
                            .px(px(5.))
                            .bg(p.panel)
                            .border_color(p.panel)
                            .aria_label(format!("Manage {}", profile.name))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_dialog(Dialog::Manage(chosen.clone()), window, cx);
                            })),
                    ),
            );
            if !expanded {
                continue;
            }
            match state {
                Some(Connection::Loading) => {
                    tree = tree.child(tree_message("Connecting…", false, p))
                }
                Some(Connection::Closing) => {
                    tree = tree.child(tree_message("Disconnecting…", false, p))
                }
                Some(Connection::Failed(error)) => tree = tree.child(tree_message(error, true, p)),
                _ => {}
            }
            if profile.engine == Engine::Postgres && self.online(id) {
                tree = self.pg_tree(tree, profile, namespaces, &token, cx);
            } else {
                tree = self.schema_tree(tree, id, namespaces, &token, cx);
            }
        }
        if self.profiles.is_empty() && self.profiles_loaded {
            tree = tree.child(tree_message("No connections yet", false, p));
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(width))
            .h_full()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .mx(px(13.))
                    .my(px(15.))
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(p.strong)
                    .bg(p.deep)
                    .text_color(p.muted)
                    .child(icon("search", p.muted, 15.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .h(px(30.))
                            .child(self.search.clone()),
                    )
                    .when(self.search_text.is_empty(), |d| {
                        d.child(div().text_size(px(10.)).child("⌘ K"))
                    })
                    .when(!self.search_text.is_empty(), |d| {
                        d.child(
                            button("clear-search", "", p, false)
                                .size(px(22.))
                                .px_0()
                                .aria_label("Clear search")
                                .child(icon("x", p.muted, 13.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_text.clear();
                                    this.search.update(cx, |editor, cx| {
                                        editor.set_text(String::new(), cx)
                                    });
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(13.))
                    .pb(px(5.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.secondary)
                    .child("Connections")
                    .child(
                        button("add-connection", "", p, false)
                            .size(px(25.))
                            .px_0()
                            .child(icon("plus", p.accent, 16.))
                            .aria_label("New connection")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_connection(None, window, cx);
                            })),
                    ),
            )
            .child(tree)
            .child(
                div()
                    .px(px(12.))
                    .py(px(11.))
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        button("sidebar-add-connection", "", p, false)
                            .w_full()
                            .justify_start()
                            .gap(px(7.))
                            .aria_label("New connection")
                            .child(icon("plus", p.accent, 15.))
                            .child("New connection")
                            .child(div().flex_1())
                            .child(div().text_size(px(10.)).text_color(p.muted).child("⇧⌘ N"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_connection(None, window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("explorer-grip")
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(px(5.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .track_focus(&self.resize_focus)
                    .focusable()
                    .tab_stop(true)
                    .aria_label("Resize Explorer")
                    .focus_visible(move |d| d.bg(p.primary))
                    .hover(move |d| d.bg(p.selected))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            if event.click_count == 2 {
                                this.prefs.sidebar_widths.remove("explorer");
                                this.persist(cx);
                                cx.notify();
                            } else {
                                this.resize_focus.focus(window, cx);
                                this.explorer_drag = Some((event.position.x, width));
                            }
                        }),
                    )
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        let value = match event.keystroke.key.as_str() {
                            "left" => width - 16.,
                            "right" => width + 16.,
                            "home" => 175.,
                            "end" => 640.,
                            _ => return,
                        };
                        this.prefs.sidebar_widths.insert("explorer".into(), value);
                        this.persist(cx);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .id("tabs")
            .role(Role::TabList)
            .aria_label("Open tabs")
            .flex()
            .items_stretch()
            .h(px(40.))
            .flex_shrink_0()
            .overflow_x_scroll()
            .bg(p.deep)
            .border_b_1()
            .border_color(p.border)
            .children(
                self.prefs
                    .tabs
                    .iter()
                    .filter(|tab| self.base_profile(tab.connection_id()).is_some())
                    .map(|tab| {
                        let id = tab.id().to_string();
                        let title = match connection_target(tab.connection_id()).1 {
                            Some(db) => format!("{db} · {}", tab.title()),
                            None => tab.title().to_owned(),
                        };
                        let close = id.clone();
                        let is_active = id == self.prefs.active;
                        let busy = self.tab_busy(&id, cx);
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(4.))
                            .pl(px(14.))
                            .pr(px(8.))
                            .min_w(px(122.))
                            .max_w(px(210.))
                            .border_r_1()
                            .border_t_2()
                            .border_color(if is_active { p.primary } else { p.deep })
                            .bg(if is_active { p.surface } else { p.deep })
                            .child(
                                div()
                                    .id(SharedString::from(format!("tab:{}", id.clone())))
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .h_full()
                                    .max_w(px(210.))
                                    .focusable()
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .hover(move |d| d.text_color(p.accent_text))
                                    .role(Role::Tab)
                                    .aria_selected(is_active)
                                    .aria_label(title.clone())
                                    .child(icon(
                                        match tab {
                                            Tab::Query { .. } => "square-terminal",
                                            Tab::Table { object, .. }
                                                if object.kind.contains("view") =>
                                            {
                                                "layers-3"
                                            }
                                            _ => "table-2",
                                        },
                                        if is_active { p.accent } else { p.muted },
                                        15.,
                                    ))
                                    .child(div().text_ellipsis().min_w_0().child(title))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_tab(id.clone(), cx)
                                    })),
                            )
                            .child(
                                button(
                                    SharedString::from(format!("close:{}", close.clone())),
                                    "×",
                                    p,
                                    false,
                                )
                                .h(px(23.))
                                .px(px(4.))
                                .border_color(if is_active { p.surface } else { p.deep })
                                .bg(if is_active { p.surface } else { p.deep })
                                .aria_label("Close tab")
                                .when(busy, |d| d.opacity(0.45))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.close_tab(&close, cx)),
                                ),
                            )
                    }),
            )
    }

    fn active_body(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if let Some(error) = &self.profile_error {
            return notice(error.clone(), p, true).into_any_element();
        }
        let active = self.active().cloned();
        if let Some(tab) = active {
            let id = tab.id().to_owned();
            if let Some(profile) = self.profile(tab.connection_id()) {
                return match tab {
                    Tab::Table { object, .. } => {
                        let entity = self.table_views.get(&id).cloned().unwrap_or_else(|| {
                            let pane = cx.new(|cx| {
                                TablePane::new(
                                    profile.clone(),
                                    object,
                                    self.desktop.workspace.clone(),
                                    self.runtime.clone(),
                                    cx,
                                )
                            });
                            pane.update(cx, |pane, cx| {
                                pane.set_palette(p, cx);
                                for key in ["inspector", "schema-details"] {
                                    pane.set_panel_width(
                                        key,
                                        self.prefs.sidebar_widths.get(key).copied(),
                                        cx,
                                    );
                                }
                            });
                            let connection = profile.id.clone();
                            self.subscribe_table(&pane, connection, cx);
                            self.table_views.insert(id.clone(), pane.clone());
                            pane
                        });
                        let viewport = f32::from(window.viewport_size().width);
                        let width = viewport
                            - if self.prefs.explorer {
                                self.width(viewport)
                            } else {
                                0.
                            };
                        entity.update(cx, |pane, cx| {
                            pane.set_content_width(px(width), cx);
                            pane.set_status(true, self.online(&profile.id), cx);
                        });
                        entity.into_any_element()
                    }
                    Tab::Query { .. } => self.query_body(tab, profile, window, cx),
                };
            }
        }
        empty(
            if self.profiles.is_empty() {
                "Connect to a database"
            } else {
                "Open a table or run SQL"
            },
            if self.profiles.is_empty() {
                "Add a connection to start exploring your data."
            } else {
                "Choose an object in the explorer or open a new query."
            },
            p,
        )
        .into_any_element()
    }

    fn subscribe_table(
        &mut self,
        pane: &Entity<TablePane>,
        connection: String,
        cx: &mut Context<Self>,
    ) {
        self._subscriptions
            .push(cx.subscribe(pane, move |this, _, event, cx| match event {
                TableEvent::Query(object) => {
                    if let Some(profile) = this.profile(&connection) {
                        let sql = query_flow::object_sql(&profile, object);
                        let location = object.location.clone();
                        let id = Uuid::new_v4().to_string();
                        this.prefs.tabs.push(Tab::Query {
                            id: id.clone(),
                            connection_id: connection.clone(),
                            title: object.name.clone(),
                            sql,
                            location,
                        });
                        this.select_tab(id, cx);
                    }
                }
                TableEvent::Connect => this.ensure_connection(connection.clone(), cx),
                TableEvent::Notice(message) => this.notify(message.clone(), cx),
                TableEvent::Busy => cx.notify(),
                TableEvent::WidthChanged { panel, width } => {
                    if let Some(width) = width {
                        this.prefs.sidebar_widths.insert((*panel).into(), *width);
                    } else {
                        this.prefs.sidebar_widths.remove(*panel);
                    }
                    this.persist(cx);
                }
            }));
    }

    fn statusbar(&self) -> Div {
        let p = self.palette;
        let profile = self
            .active()
            .and_then(|tab| self.profile(tab.connection_id()))
            .or_else(|| self.profile(&self.connection_focus));
        let state = profile
            .as_ref()
            .and_then(|profile| self.connections.get(&profile.id));
        let state_color = match state {
            Some(Connection::Online(_)) => p.green,
            Some(Connection::Loading | Connection::Closing) => p.yellow,
            Some(Connection::Failed(_)) => p.red,
            None => p.muted,
        };
        let details = match (profile, state) {
            (Some(profile), Some(Connection::Loading)) => format!("Connecting {}…", profile.name),
            (Some(profile), _) => match connection_target(&profile.id).1 {
                Some(db) => format!("{} · {db}", profile.name),
                None => format!("{} · {}", profile.name, engine_name(profile.engine)),
            },
            (None, _) => "No active connection".into(),
        };
        let count = self
            .profiles
            .iter()
            .filter(|profile| self.online(&profile.id))
            .count();
        let connections = if count == 1 {
            "active connection"
        } else {
            "active connections"
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(11.))
            .h(px(28.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(p.border)
            .bg(p.titlebar)
            .text_color(p.muted)
            .text_size(px(11.))
            .child(div().size(px(7.)).rounded_full().bg(state_color))
            .child(details)
            .child(div().flex_1())
            .child(
                div().id("workspace-status").role(Role::Status).child(
                    self.toast
                        .clone()
                        .unwrap_or_else(|| format!("{count} {connections}")),
                ),
            )
    }
}

impl Render for Rowlark {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let width = f32::from(window.viewport_size().width);
        let body = self.active_body(window, cx);
        div()
            .id("workspace-root")
            .key_context("Workspace")
            .track_focus(&self.root_focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.surface)
            .text_color(p.text)
            .font_family(".SystemUIFont")
            .text_size(px(13.))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                if !this.blocked(cx) {
                    this.prefs.explorer = true;
                    this.search.read(cx).focus_handle(cx).focus(window, cx);
                    this.persist(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &NewQuery, window, cx| {
                if !this.blocked(cx) {
                    this.open_query(None, None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewConnection, window, cx| {
                if !this.blocked(cx) {
                    this.open_connection(None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if this.blocked(cx) || !this.profiles_loaded {
                    return;
                }
                if let Some(id) = this.active().map(|tab| tab.id().to_owned()) {
                    this.close_tab(&id, cx);
                } else if this.prefs.tabs.is_empty() {
                    cx.hide();
                }
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, _, cx| cx.hide()))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.pg_menu.take().is_some() {
                    cx.notify();
                } else if let Some(form) = &mut this.connection_form
                    && form.choices.take().is_some()
                {
                    cx.notify();
                } else if this.dialog.is_some() {
                    this.close_dialog(window, cx);
                } else if let Some(pane) = this.table_views.get(&this.prefs.active) {
                    pane.update(cx, |pane, cx| pane.dismiss(window, cx));
                } else if let Some(query) = this.query_views.get_mut(&this.prefs.active) {
                    query.dismiss_export();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_, _: &NextField, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &PreviousField, window, cx| window.focus_prev(cx)))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if let Some((from, original)) = this.explorer_drag {
                    this.prefs.sidebar_widths.insert(
                        "explorer".into(),
                        (original + f32::from(event.position.x - from)).clamp(175., 640.),
                    );
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.explorer_drag.take().is_some() {
                        this.persist(cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.explorer_drag.take().is_some() {
                        this.persist(cx);
                    }
                }),
            )
            .child(self.titlebar(cx))
            .when_some(self.state_error.clone(), |d, error| {
                d.child(notice(error, p, true))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .when(self.prefs.explorer, |d| d.child(self.explorer(width, cx)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(self.tabs(cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(body),
                            ),
                    ),
            )
            .child(self.statusbar())
            .when_some(self.pg_menu.clone(), |d, menu| {
                d.child(self.pg_item_menu(menu, cx))
            })
            .when_some(self.dialog.clone(), |d, dialog| {
                d.child(self.render_dialog(dialog, window, cx))
            })
    }
}

fn tree_message(message: &str, error: bool, p: Palette) -> Div {
    div()
        .pl(px(24.))
        .py(px(4.))
        .text_size(px(11.))
        .text_color(if error { p.red } else { p.muted })
        .child(message.to_owned())
}

fn engine_name(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "PostgreSQL",
        Engine::Mysql => "MySQL",
        Engine::Bigquery => "BigQuery",
        Engine::Sqlite => "SQLite",
    }
}

fn engine_badge(engine: Engine, p: Palette) -> Div {
    let (label, text, bg) = match engine {
        Engine::Postgres => ("database", p.blue, p.blue_bg),
        Engine::Mysql => ("server", p.yellow, p.yellow_bg),
        Engine::Bigquery => ("search", p.blue, p.blue_bg),
        Engine::Sqlite => ("database", p.green, p.green_bg),
    };
    div()
        .size(px(28.))
        .flex_shrink_0()
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .bg(bg)
        .child(icon(label, text, 15.))
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(chars)
        .collect()
}
