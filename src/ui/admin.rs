use super::*;
use crate::context::workspace::domain::admin::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AdminAction {
    Edit,
    Delete,
}

pub(super) struct Admin {
    action: AdminAction,
    root: String,
    catalog: Arc<PgCatalog>,
    draft: PgDraft,
    name: Entity<SqlEditor>,
    password: Entity<SqlEditor>,
    limit: Entity<SqlEditor>,
    search: Entity<SqlEditor>,
    _subscription: Subscription,
    review: Option<(String, bool)>,
    parent: Option<PgEditor>,
}

fn field(label: &'static str, editor: &Entity<SqlEditor>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(div().h(px(33.)).child(editor.clone()))
}

fn row() -> Div {
    div().flex().items_center().gap(px(6.)).flex_shrink_0()
}

fn footer() -> Div {
    row().flex_1().justify_end()
}

impl Admin {
    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        for editor in [&self.name, &self.limit, &self.search, &self.password] {
            editor.update(cx, |field, cx| field.set_palette(palette, cx));
        }
    }

    fn read_fields(&mut self, cx: &App) {
        self.draft.name = self.name.read(cx).text().to_owned();
        self.draft.limit = self.limit.read(cx).text().to_owned();
    }
}

impl Rowlark {
    pub(super) fn open_admin(
        &mut self,
        root: String,
        editor: PgEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_admin_action(root, editor, AdminAction::Edit, window, cx);
    }

    pub(super) fn open_admin_action(
        &mut self,
        root: String,
        editor: PgEditor,
        action: AdminAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_busy {
            return;
        }
        let parent = if matches!(editor, PgEditor::Objects { .. }) {
            if let Some(admin) = &mut self.admin {
                admin.read_fields(cx);
                let changed = admin
                    .catalog
                    .draft(admin.draft.editor.clone())
                    .is_ok_and(|d| d != admin.draft);
                if changed || !admin.password.read(cx).text().is_empty() {
                    self.dialog_error = Some(
                        "Apply or discard your pending edits before opening object permissions."
                            .into(),
                    );
                    cx.notify();
                    return;
                }
                Some(admin.draft.editor.clone())
            } else {
                None
            }
        } else {
            None
        };
        self.admin = None;
        self.show_dialog(Dialog::Admin, window, cx);
        self.dialog_busy = true;
        let workspace = self.desktop.workspace.clone();
        let id = root.clone();
        let task = self.runtime.spawn(async move {
            let catalog = workspace.pg_catalog(&id, &editor).await?;
            let draft = catalog.draft(editor)?;
            Ok::<_, crate::context::workspace::domain::Failure>((catalog, draft))
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.message));
            let _ = entity.update_in(cx, |this, window, cx| {
                this.dialog_busy = false;
                let (catalog, draft) = match result {
                    Ok(value) => value,
                    Err(message) => {
                        this.dialog_error = Some(message);
                        cx.notify();
                        return;
                    }
                };
                let p = this.palette;
                let mut input = |value: String, label: &'static str, secret| {
                    cx.new(|cx| {
                        let mut field = SqlEditor::field(value, label, secret, cx);
                        field.set_palette(p, cx);
                        field
                    })
                };
                let name = input(draft.name.clone(), "Name", false);
                let password = input(
                    String::new(),
                    if draft.editor.original().is_some() {
                        "Keep existing password"
                    } else {
                        "Optional password"
                    },
                    true,
                );
                let limit = input(draft.limit.clone(), "Connection limit", false);
                let search = input(String::new(), "Filter by name", false);
                let subscription =
                    cx.subscribe(&search, |_, _, _: &SqlEditorEvent, cx| cx.notify());
                if action == AdminAction::Edit && !matches!(draft.editor, PgEditor::Objects { .. })
                {
                    name.read(cx).focus_handle(cx).focus(window, cx);
                }
                this.admin = Some(Admin {
                    action,
                    root,
                    catalog: Arc::new(catalog),
                    draft,
                    name,
                    password,
                    limit,
                    search,
                    _subscription: subscription,
                    review: None,
                    parent,
                });
                if action == AdminAction::Delete {
                    this.review_admin(true, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn review_admin(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.admin else { return };
        form.read_fields(cx);
        let password = form.password.read(cx).text();
        match form.draft.plan(&form.catalog, password, remove) {
            Ok(plan) => {
                form.review = Some((plan.preview(), remove));
                self.dialog_error = None;
                self.dialog_focus.focus(window, cx);
            }
            Err(error) => self.dialog_error = Some(error.message),
        }
        cx.notify();
    }

    fn apply_admin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_busy {
            return;
        }
        let Some(form) = &self.admin else { return };
        let Some((review, remove)) = form.review.clone() else {
            return;
        };
        let root = form.root.clone();
        let draft = form.draft.clone();
        let catalog = form.catalog.clone();
        let password = form.password.read(cx).text().to_owned();
        let affected = match &draft.editor {
            PgEditor::Database(Some(old)) if remove || old != &draft.name => {
                Some((old.clone(), draft.name.clone()))
            }
            _ => None,
        };
        if let Some((old, _)) = &affected {
            let target = format!("{root}/{old}");
            if self
                .prefs
                .tabs
                .iter()
                .any(|tab| tab.connection_id() == target && self.tab_busy(tab.id(), cx))
            {
                self.dialog_error = Some("Finish active operations on the database first.".into());
                cx.notify();
                return;
            }
        }
        let parent = form.parent.clone();
        let id = root.clone();
        let workspace = self.desktop.workspace.clone();
        self.dialog_busy = true;
        self.dialog_error = None;
        cx.notify();
        let task = self.runtime.spawn(async move {
            workspace
                .pg_apply(&id, &catalog, &draft, &password, remove, &review)
                .await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task
                .await
                .map_err(|e| (false, e.to_string()))
                .and_then(|r| r.map_err(|e| (e.code == "partial", e.message)));
            let _ = entity.update_in(cx, |this, window, cx| {
                this.dialog_busy = false;
                if let Some((old, new)) = affected {
                    let renamed = (result.is_ok() && !remove).then_some(new);
                    let dropped = result.is_ok() && remove;
                    this.invalidate_database(&root, &old, renamed, dropped, cx);
                }
                if result.is_ok() || matches!(result, Err((true, _))) {
                    this.connections.remove(&root);
                    this.ensure_connection(root.clone(), cx);
                }
                match result {
                    Ok(()) => {
                        if let Some(editor) = parent {
                            this.open_admin(root, editor, window, cx);
                        } else {
                            this.close_dialog(window, cx);
                        }
                        this.notify("PostgreSQL changes applied.", cx);
                    }
                    Err((_, message)) => {
                        this.dialog_error = Some(message);
                        if let Some(form) = &mut this.admin {
                            form.review = None;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn invalidate_database(
        &mut self,
        root: &str,
        old: &str,
        new: Option<String>,
        dropped: bool,
        cx: &mut Context<Self>,
    ) {
        let old_id = format!("{root}/{old}");
        self.connections.remove(&old_id);
        self.connection_generation.remove(&old_id);
        self.expanded.remove(&old_id);
        self.expanded_namespaces.retain(|(id, _)| id != &old_id);
        self.catalog.retain(|(id, _), _| id != &old_id);
        self.columns.retain(|(id, _, _), _| id != &old_id);
        self.table_views.retain(|id, _| {
            !self
                .prefs
                .tabs
                .iter()
                .any(|tab| tab.id() == id && tab.connection_id() == old_id)
        });
        self.query_views.retain(|_, view| view.connection != old_id);
        if let Some(new) = new {
            let target = format!("{root}/{new}");
            self.prefs.retarget(&old_id, &target);
            if self.connection_focus == old_id {
                self.connection_focus = target;
            }
        } else if dropped {
            // Keep SQL drafts, but never silently run them on a replacement database.
            self.prefs
                .tabs
                .retain(|tab| tab.connection_id() != old_id || matches!(tab, Tab::Query { .. }));
            let retired = format!("removed-{}", Uuid::new_v4());
            self.prefs.retarget(&old_id, &retired);
            self.prefs.tabs.retain(|tab| {
                if let Tab::Query {
                    connection_id,
                    title,
                    sql,
                    ..
                } = tab
                    && connection_id == &retired
                    && !sql.trim().is_empty()
                {
                    self.prefs.saved.push(QueryRecord {
                        id: Uuid::new_v4().to_string(),
                        connection_id: retired.clone(),
                        title: format!("{old} · {title}"),
                        sql: sql.clone(),
                        date: chrono::Utc::now().timestamp_millis(),
                    });
                }
                tab.connection_id() != retired
            });
            self.ensure_visible_tab();
            if self.connection_focus == old_id {
                self.connection_focus = root.into();
            }
        } else if self
            .active()
            .is_some_and(|tab| tab.connection_id() == old_id)
        {
            self.ensure_connection(old_id, cx);
        }
        self.persist(cx);
    }

    pub(super) fn render_admin(&self, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let p = self.palette;
        let Some(form) = &self.admin else {
            return (
                "PostgreSQL".into(),
                div()
                    .child(if self.dialog_busy {
                        "Loading permissions…"
                    } else {
                        "Could not load permissions."
                    })
                    .into_any_element(),
                footer(),
            );
        };
        let root = form.root.clone();
        let draft = &form.draft;
        let database = matches!(draft.editor, PgEditor::Database(_));
        let user = matches!(draft.editor, PgEditor::User(_));
        let scope = self
            .base_profile(&root)
            .map(|p| {
                format!(
                    "{} · {} · {} · {}",
                    p.name, p.environment, form.catalog.current_user, form.catalog.current_db
                )
            })
            .unwrap_or_default();
        let mut body = div().flex().flex_col().gap(px(10.)).flex_shrink_0().child(
            div()
                .text_size(px(11.))
                .text_color(p.secondary)
                .child(scope),
        );
        let mut actions = footer();
        let direct_delete = form.action == AdminAction::Delete;
        let delete_title = if database {
            "Delete database"
        } else {
            "Delete user"
        };
        if direct_delete && form.review.is_none() {
            return (
                delete_title.into(),
                body.child(draft.name.clone()).into_any_element(),
                actions
                    .child(button("admin-cancel", "Cancel", p, false).on_click(
                        cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                    )),
            );
        }
        if let Some((sql, remove)) = &form.review {
            let mut warning = if *remove {
                "This permanently deletes the role. PostgreSQL will reject deletion if the role owns objects or still has dependent privileges."
            } else {
                "Check the target and statements before applying."
            };
            if matches!(draft.editor, PgEditor::User(Some(_)))
                && !*remove
                && draft.editor.original() != Some(&draft.name)
            {
                warning = "Renaming a user clears an MD5 password. Set a new password if needed.";
            }
            if matches!(draft.editor, PgEditor::Database(None)) && sql.lines().count() > 1 {
                warning = "Database creation commits separately. If permissions fail, the database will still exist.";
            }
            if *remove && database {
                warning = "This permanently deletes the database and all its data. Open SQL drafts will move to Saved queries. Active sessions can block deletion.";
            }
            if !*remove
                && draft
                    .rows
                    .iter()
                    .any(|r| r.rights.direct & !r.selected != 0)
            {
                body=body.child(notice("Revoking direct privileges can leave access through PUBLIC, role membership or superuser rights.", p, false));
            }
            body = body.child(notice(warning, p, *remove)).child(
                div()
                    .p(px(12.))
                    .rounded(px(7.))
                    .bg(p.deep)
                    .font_family("Menlo")
                    .text_size(px(11.))
                    .child(sql.clone()),
            );
            if self.dialog_busy {
                actions = actions.child("Applying…");
            } else {
                actions = actions
                    .child(
                        button(
                            "admin-back",
                            if direct_delete { "Cancel" } else { "Back" },
                            p,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if direct_delete {
                                    this.close_dialog(window, cx);
                                    return;
                                }
                                if let Some(form) = &mut this.admin {
                                    form.review = None;
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button(
                            "admin-confirm",
                            if *remove {
                                "Confirm deletion"
                            } else {
                                "Apply changes"
                            },
                            p,
                            true,
                        )
                        .when(*remove, |b| b.bg(p.red).border_color(p.red))
                        .on_click(cx.listener(|this, _, window, cx| this.apply_admin(window, cx))),
                    );
            }
            return (
                if *remove {
                    delete_title
                } else {
                    "Review PostgreSQL changes"
                }
                .into(),
                body.into_any_element(),
                actions,
            );
        }
        let token = form.search.read(cx).text().trim().to_lowercase();
        let title = match &draft.editor {
            PgEditor::Database(name) => {
                body = body.child(
                    row()
                        .child(field("Database name", &form.name))
                        .child(field("Connection limit (−1 unlimited)", &form.limit)),
                );
                if name.is_some() {
                    "Edit database"
                } else {
                    "New database"
                }
                .to_owned()
            }
            PgEditor::User(name) => {
                body = body.child(
                    row()
                        .child(field("User name", &form.name))
                        .child(field("Password", &form.password)),
                );
                let mut flags = row();
                for (i, flag) in FLAGS.iter().enumerate() {
                    flags = flags.child(
                        button(
                            ("pg-flag", i),
                            format!("{} {flag}", if draft.flags[i] { "✓" } else { "○" }),
                            p,
                            draft.flags[i],
                        )
                        .h(px(27.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = &mut this.admin {
                                form.draft.flags[i] ^= true;
                            }
                            cx.notify();
                        })),
                    );
                }
                body = body.child(flags);
                if name.is_some() {
                    "Edit user"
                } else {
                    "New user"
                }
                .to_owned()
            }
            PgEditor::Objects { db, role } => format!("{db} · {role}"),
        };
        body=body.child(notice(if database {
            "Select one owner. PUBLIC applies to all users. ✓ direct grant · ◇ effective without a direct grant · − absent."
        } else if user {
            "Owner transfers ownership. To replace an existing owner, edit the database. ✓ direct grant · ◇ effective via PUBLIC or roles · − absent."
        } else {
            "Grant schema USAGE as well as table privileges. ✓ direct grant · ◇ effective without a direct grant · − absent."
        },p,false)).child(div().h(px(33.)).child(form.search.clone()));
        body = body.child(self.permissions(form, &token, cx));
        let parent = form.parent.clone();
        actions = actions.child(
            button(
                "pg-cancel",
                if parent.is_some() { "Back" } else { "Cancel" },
                p,
                false,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(editor) = &parent {
                    this.open_admin(root.clone(), editor.clone(), window, cx);
                } else {
                    this.close_dialog(window, cx);
                }
            })),
        );
        if draft.editor.original().is_some() {
            actions = actions.child(
                button("pg-delete", "Delete…", p, false)
                    .text_color(p.red)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.review_admin(true, window, cx)),
                    ),
            );
        }
        actions = actions.child(
            button("pg-review", "Review SQL", p, true)
                .on_click(cx.listener(|this, _, window, cx| this.review_admin(false, window, cx))),
        );
        (title, body.into_any_element(), actions)
    }

    fn permissions(&self, form: &Admin, token: &str, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let draft = &form.draft;
        let database = matches!(draft.editor, PgEditor::Database(_));
        let mut list = div().flex().flex_col().gap(px(5.)).flex_shrink_0();
        let mut last = None;
        for (index, entry) in draft.rows.iter().enumerate() {
            let (kind, label) = match &entry.target {
                PgTarget::Database(_) if database => (
                    "User",
                    if entry.role.is_empty() {
                        "PUBLIC".to_owned()
                    } else {
                        entry.role.clone()
                    },
                ),
                PgTarget::Database(name) => ("Database", name.clone()),
                PgTarget::Schema(name) => ("Schema", name.clone()),
                PgTarget::Table(schema, name) => ("Table", format!("{schema}.{name}")),
            };
            if !label.to_lowercase().contains(token) {
                continue;
            }
            let db_row = matches!(entry.target, PgTarget::Database(_));
            let objects = db_row && draft.editor.original().is_some();
            let labels = entry.target.privileges();
            if last != Some(kind) {
                last = Some(kind);
                let mut header = row()
                    .text_size(px(10.))
                    .text_color(p.secondary)
                    .mt(px(6.))
                    .child(div().flex_1().child(kind));
                if db_row {
                    header = header.child(div().w(px(52.)).text_center().child("OWNER"));
                }
                for &privilege in labels {
                    header = header.child(div().w(px(72.)).text_center().child(privilege));
                }
                if objects {
                    header = header.child(div().w(px(68.)));
                }
                list = list.child(header);
            }
            let mut line = row().border_b_1().border_color(p.border).pb(px(5.)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_ellipsis().child(label.clone()))
                    .when(kind == "Database", |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(p.muted)
                                .text_ellipsis()
                                .child(format!("Owner · {}", entry.original_owner)),
                        )
                    }),
            );
            if db_row {
                if database && entry.role.is_empty() {
                    line = line.child(div().w(px(52.)));
                } else {
                    line = line.child(
                        button(
                            ("owner", index),
                            if entry.owner { "●" } else { "○" },
                            p,
                            entry.owner,
                        )
                        .aria_label(format!("Owner · {label}"))
                        .w(px(52.))
                        .h(px(26.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(form) = &mut this.admin else { return };
                            if database {
                                for (i, row) in form.draft.rows.iter_mut().enumerate() {
                                    row.owner = i == index;
                                }
                            } else {
                                let row = &mut form.draft.rows[index];
                                if row.role != row.original_owner {
                                    row.owner ^= true;
                                } else {
                                    this.dialog_error = Some(
                                        "Choose the replacement owner in the database editor."
                                            .into(),
                                    );
                                }
                            }
                            cx.notify();
                        })),
                    );
                }
            }
            for (i, privilege) in labels.iter().enumerate() {
                let bit = 1 << i;
                let selected = entry.selected & bit != 0;
                let inherited = entry.rights.direct & bit == 0 && entry.rights.effective & bit != 0;
                line = line.child(
                    button(
                        ("grant", index * 4 + i),
                        if selected {
                            "✓"
                        } else if inherited {
                            "◇"
                        } else {
                            "−"
                        },
                        p,
                        selected,
                    )
                    .w(px(72.))
                    .h(px(26.))
                    .aria_label(format!("{privilege} · {label}"))
                    .role(Role::CheckBox)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(form) = &mut this.admin {
                            form.draft.rows[index].selected ^= bit;
                        }
                        cx.notify();
                    })),
                );
            }
            if objects && let PgTarget::Database(db) = &entry.target {
                if entry.role.is_empty() {
                    line = line.child(div().w(px(68.)));
                } else {
                    let root = form.root.clone();
                    let editor = PgEditor::Objects {
                        db: db.clone(),
                        role: entry.role.clone(),
                    };
                    line = line.child(
                        button(("objects", index), "Objects", p, false)
                            .w(px(68.))
                            .h(px(26.))
                            .px(px(4.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_admin(root.clone(), editor.clone(), window, cx)
                            })),
                    );
                }
            }
            list = list.child(line);
        }
        if last.is_none() {
            list = list.child("No matching entries");
        }
        list
    }
}
