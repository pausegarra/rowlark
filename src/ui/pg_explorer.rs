use super::{admin::AdminAction, *};
use crate::context::workspace::domain::admin::{PgCatalog, PgEditor, PgRole};

#[derive(Default)]
pub(super) struct PgExplorer {
    pub users: bool,
    catalog: Option<Result<PgCatalog, String>>,
    collapsed: bool,
    selected_role: Option<String>,
}

#[derive(Clone)]
pub(super) struct ItemMenu {
    root: String,
    editor: PgEditor,
    position: Point<Pixels>,
}

impl PgExplorer {
    fn catalog(&self) -> Option<&PgCatalog> {
        self.catalog.as_ref()?.as_ref().ok()
    }
}

impl Rowlark {
    pub(super) fn load_pg_explorer(&mut self, root: String, cx: &mut Context<Self>) {
        let generation = self.connection_generation.get(&root).copied();
        self.pg_explorers.entry(root.clone()).or_default().catalog = None;
        let workspace = self.desktop.workspace.clone();
        let id = root.clone();
        let task = self.runtime.spawn(async move {
            // The new-database catalog contains roles and database names without per-role ACLs.
            workspace.pg_catalog(&id, &PgEditor::Database(None)).await
        });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.message));
            let _ = entity.update(cx, |this, cx| {
                if this.online(&root)
                    && this.connection_generation.get(&root).copied() == generation
                    && let Some(pg) = this.pg_explorers.get_mut(&root)
                {
                    pg.catalog = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn pg_matches(
        &self,
        profile: &Profile,
        namespaces: &[Namespace],
        token: &str,
    ) -> bool {
        let state = self.pg_explorers.get(&profile.id);
        let catalog = state.and_then(PgExplorer::catalog);
        let matches = |s: &str| s.to_lowercase().contains(token);
        if state.is_some_and(|pg| pg.users) {
            return catalog.is_some_and(|c| c.roles.iter().any(|r| matches(&r.name)));
        }
        self.matches_catalog(&profile.id, token)
            || if profile.postgres_server() {
                namespaces
                    .iter()
                    .any(|db| self.matches_catalog(&profile.database_id(&db.name), token))
            } else {
                matches(&profile.database)
                    || catalog.is_some_and(|c| c.databases.iter().any(|d| matches(&d.name)))
            }
    }

    fn pg_tabs(&self, id: &str, users: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        div()
            .id(SharedString::from(format!("pg-tabs:{id}")))
            .flex()
            .gap(px(2.))
            .mx(px(5.))
            .my(px(5.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(p.deep)
            .role(Role::TabList)
            .children(
                [(false, "Databases"), (true, "Users")]
                    .into_iter()
                    .map(|(roles, label)| {
                        let root = id.to_owned();
                        let active = roles == users;
                        button(
                            SharedString::from(format!("pg-tab:{root}:{label}")),
                            label,
                            p,
                            false,
                        )
                        .role(Role::Tab)
                        .aria_selected(active)
                        .flex_1()
                        .min_w_0()
                        .px(px(3.))
                        .h(px(26.))
                        .text_size(px(11.))
                        .bg(if active { p.raised } else { p.deep })
                        .border_color(if active { p.border } else { p.deep })
                        .text_color(if active { p.accent_text } else { p.muted })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let pg = this.pg_explorers.entry(root.clone()).or_default();
                            let retry = matches!(pg.catalog, Some(Err(_)));
                            let refresh = roles && (pg.users != roles || retry);
                            pg.users = roles;
                            if refresh || retry {
                                this.load_pg_explorer(root.clone(), cx);
                            }
                            cx.notify();
                        }))
                    }),
            )
    }

    fn pg_item(&self, root: &str, editor: PgEditor, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let name = editor.original().unwrap_or_default().to_owned();
        let kind = if matches!(editor, PgEditor::User(_)) {
            "role"
        } else {
            "database"
        };
        let root = root.to_owned();
        let selected = self
            .pg_menu
            .as_ref()
            .is_some_and(|m| m.root == root && m.editor == editor);
        let keyboard_id = root.clone();
        let keyboard_editor = editor.clone();
        div()
            .id(SharedString::from(format!("{kind}:{root}:{name}")))
            .ml(px(14.))
            .h(px(30.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .focusable()
            .tab_stop(true)
            .aria_label(name)
            .when(selected, |d| d.bg(p.selected).text_color(p.accent_text))
            .hover(move |d| d.bg(p.hover))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.pg_menu = Some(ItemMenu {
                        root: root.clone(),
                        editor: editor.clone(),
                        position: event.position,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "f2" {
                    this.open_admin(keyboard_id.clone(), keyboard_editor.clone(), window, cx);
                    cx.stop_propagation();
                }
            }))
    }

    pub(super) fn pg_item_menu(&self, menu: ItemMenu, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let (edit, delete) = if matches!(menu.editor, PgEditor::Database(_)) {
            ("Edit database", "Delete database")
        } else {
            ("Edit user", "Delete user")
        };
        let item = |id: &'static str, label: &'static str, glyph, action| {
            let root = menu.root.clone();
            let editor = menu.editor.clone();
            let danger = action == AdminAction::Delete;
            button(id, "", p, false)
                .role(Role::MenuItem)
                .aria_label(label)
                .w_full()
                .h(px(29.))
                .justify_start()
                .gap(px(8.))
                .bg(p.raised)
                .border_color(p.raised)
                .when(danger, |b| b.text_color(p.red))
                .child(icon(glyph, if danger { p.red } else { p.secondary }, 14.))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_admin_action(root.clone(), editor.clone(), action, window, cx);
                }))
        };
        deferred(
            anchored().position(menu.position).snap_to_window().child(
                div()
                    .id("pg-item-menu")
                    .role(Role::Menu)
                    .occlude()
                    .w(px(182.))
                    .p(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.strong)
                    .bg(p.raised)
                    .shadow_md()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.pg_menu = None;
                        cx.notify();
                    }))
                    .child(item("pg-edit", edit, "pencil", AdminAction::Edit))
                    .child(div().my(px(3.)).h(px(1.)).bg(p.border))
                    .child(item("pg-delete", delete, "trash-2", AdminAction::Delete)),
            ),
        )
        .priority(3)
    }

    fn pg_role_row(&self, root: &str, role: &PgRole, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let id = root.to_owned();
        let name = role.name.clone();
        self.pg_item(root, PgEditor::User(Some(name.clone())), cx)
            .cursor_pointer()
            .when(
                self.pg_explorers
                    .get(root)
                    .and_then(|pg| pg.selected_role.as_ref())
                    == Some(&name),
                |d| d.bg(p.selected),
            )
            .child(icon(
                if role.flags[0] { "key-round" } else { "lock" },
                p.muted,
                14.,
            ))
            .child(div().min_w_0().flex_1().text_ellipsis().child(name.clone()))
            .when(role.superuser || !role.flags[0], |d| {
                d.child(
                    div()
                        .text_size(px(10.))
                        .text_color(p.muted)
                        .child(if !role.flags[0] {
                            "No login"
                        } else {
                            "Superuser"
                        }),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pg_explorers
                    .entry(id.clone())
                    .or_default()
                    .selected_role = Some(name.clone());
                cx.notify();
            }))
    }

    pub(super) fn pg_tree(
        &self,
        mut tree: Stateful<Div>,
        profile: &Profile,
        namespaces: &[Namespace],
        token: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let id = &profile.id;
        let state = self.pg_explorers.get(id);
        let users = state.is_some_and(|pg| pg.users);
        let show_all = profile.name.to_lowercase().contains(token)
            || engine_name(profile.engine).to_lowercase().contains(token);
        let matches = |s: &str| show_all || s.to_lowercase().contains(token);
        tree = tree.child(self.pg_tabs(id, users, cx));
        let catalog = state.and_then(PgExplorer::catalog);
        if users || !profile.postgres_server() {
            match state.and_then(|s| s.catalog.as_ref()) {
                Some(Err(message)) => tree = tree.child(tree_message(message, true, p)),
                None => tree = tree.child(tree_message("Loading…", false, p)),
                _ => {}
            }
        }
        if users {
            if let Some(catalog) = catalog {
                for role in catalog.roles.iter().filter(|r| matches(&r.name)) {
                    tree = tree.child(self.pg_role_row(id, role, cx));
                }
            }
        } else {
            let server = profile.postgres_server();
            let current = profile.database.as_str();
            let names: Vec<&str> = if server {
                namespaces.iter().map(|db| db.name.as_str()).collect()
            } else {
                std::iter::once(current)
                    .chain(
                        catalog
                            .into_iter()
                            .flat_map(|c| c.databases.iter())
                            .map(|db| db.name.as_str())
                            .filter(|name| *name != current),
                    )
                    .collect()
            };
            for name in names {
                let target = if server {
                    profile.database_id(name)
                } else {
                    id.clone()
                };
                let browsable = server || name == current;
                let nested_match =
                    browsable && !token.is_empty() && self.matches_catalog(&target, token);
                if !matches(name) && !nested_match {
                    continue;
                }
                let open = nested_match
                    || if server {
                        self.expanded.contains(&target)
                    } else {
                        !state.is_some_and(|pg| pg.collapsed)
                    };
                let selected = target.clone();
                let item = self
                    .pg_item(id, PgEditor::Database(Some(name.to_owned())), cx)
                    .when(browsable, |d| {
                        d.cursor_pointer()
                            .when(self.connection_focus == target, |d| {
                                d.bg(p.selected).text_color(p.accent_text)
                            })
                            .child(icon(
                                if open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                p.muted,
                                13.,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.connection_focus = selected.clone();
                                if !server {
                                    let pg = this.pg_explorers.entry(selected.clone()).or_default();
                                    pg.collapsed = !pg.collapsed;
                                } else if this.online(&selected)
                                    && !this.expanded.insert(selected.clone())
                                {
                                    this.expanded.remove(&selected);
                                } else {
                                    this.ensure_connection(selected.clone(), cx);
                                }
                                cx.notify();
                            }))
                    })
                    .when(!browsable, |d| {
                        d.child(icon("pencil", p.muted, 13.)).text_color(p.muted)
                    })
                    .child(icon("database", p.accent, 15.))
                    .child(div().min_w_0().text_ellipsis().child(name.to_owned()));
                tree = tree.child(item);
                if browsable && open {
                    tree = match self.connections.get(&target) {
                        Some(Connection::Loading) => {
                            tree.child(tree_message("Loading schemas…", false, p))
                        }
                        Some(Connection::Failed(error)) => tree.child(tree_message(error, true, p)),
                        Some(Connection::Online(schemas)) => self.schema_tree(
                            tree,
                            &target,
                            schemas,
                            if nested_match { token } else { "" },
                            cx,
                        ),
                        _ => tree,
                    };
                }
            }
        }
        let root = id.clone();
        let label = if users { "Add user" } else { "Add database" };
        tree.child(
            button(SharedString::from(format!("pg-add:{root}")), "", p, false)
                .ml(px(14.))
                .mt(px(3.))
                .mb(px(5.))
                .px(px(6.))
                .h(px(29.))
                .justify_start()
                .gap(px(6.))
                .bg(p.panel)
                .border_color(p.panel)
                .text_color(p.accent_text)
                .aria_label(label)
                .child(icon("plus", p.accent, 14.))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_admin(
                        root.clone(),
                        if users {
                            PgEditor::User(None)
                        } else {
                            PgEditor::Database(None)
                        },
                        window,
                        cx,
                    );
                })),
        )
    }
}
