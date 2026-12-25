use gpui::{prelude::*, *};
use percent_encoding::percent_decode_str;

use super::{
    Dialog, QueryRecord, Rowlark, Tab, Theme, Uuid, engine_badge, engine_name,
    query::SqlEditor,
    theme::{Palette, button, empty, icon, notice},
    title_case,
};
use crate::context::workspace::domain::{
    ConnectionHooks, Engine, Profile, Ssh, Tls, connection_target,
};

const FIELDS: [(&str, &str, bool); 19] = [
    ("name", "My database", false),
    ("host", "localhost", false),
    ("port", "5432", false),
    ("database", "All databases", false),
    ("user", "User", false),
    ("password", "Optional", true),
    ("ca", "Optional", false),
    ("ssh_host", "SSH host", false),
    ("ssh_port", "22", false),
    ("ssh_user", "SSH user", false),
    ("ssh_key", "Use SSH agent", false),
    ("project", "my-project", false),
    ("billing", "Use data project", false),
    ("location", "EU", false),
    ("max_bytes", "Optional", false),
    ("before", "Before-connect command", false),
    ("after", "After-disconnect command", false),
    ("uri", "Connection URI", true),
    ("file", "Choose SQLite file", false),
];

pub(super) struct ConnectionForm {
    profile: Profile,
    fields: std::collections::HashMap<&'static str, Entity<SqlEditor>>,
    existing: bool,
    advanced: bool,
    certificates: bool,
    import_uri: bool,
    pub(super) choices: Option<&'static str>,
    password_initial: Option<String>,
    feedback: Option<String>,
}

fn blank(engine: Engine) -> Profile {
    Profile {
        id: Uuid::new_v4().to_string(),
        name: String::new(),
        engine,
        environment: "local".into(),
        favorite: false,
        host: "localhost".into(),
        port: if engine == Engine::Mysql { 3306 } else { 5432 },
        database: String::new(),
        user: if engine == Engine::Mysql {
            "root".into()
        } else {
            "postgres".into()
        },
        tls: Tls::Preferred,
        ca_file: String::new(),
        ssh: None,
        project: String::new(),
        billing_project: String::new(),
        location: "EU".into(),
        max_bytes_billed: String::new(),
        sqlite_path: String::new(),
        hooks: ConnectionHooks::default(),
    }
}

impl ConnectionForm {
    fn new(profile: Option<Profile>, p: Palette, cx: &mut App) -> Self {
        let existing = profile.is_some();
        let profile = profile.unwrap_or_else(|| blank(Engine::Postgres));
        let certificates = profile.ssh.is_some() || !profile.ca_file.is_empty();
        let fields = FIELDS
            .into_iter()
            .map(|(key, placeholder, masked)| {
                let placeholder = if key == "password" && existing {
                    "Keep saved Keychain password"
                } else {
                    placeholder
                };
                (
                    key,
                    cx.new(|cx| {
                        let mut field = if matches!(key, "before" | "after") {
                            SqlEditor::text_area(String::new(), placeholder, cx)
                        } else {
                            SqlEditor::field(String::new(), placeholder, masked, cx)
                        };
                        field.set_palette(p, cx);
                        field
                    }),
                )
            })
            .collect();
        let form = Self {
            profile,
            fields,
            existing,
            advanced: false,
            certificates,
            import_uri: false,
            password_initial: None,
            feedback: None,
            choices: None,
        };
        form.sync(false, cx);
        form
    }

    pub(super) fn set_palette(&self, p: Palette, cx: &mut App) {
        for field in self.fields.values() {
            field.update(cx, |field, cx| field.set_palette(p, cx));
        }
    }

    fn set_editable(&self, editable: bool, cx: &mut App) {
        for field in self.fields.values() {
            field.update(cx, |field, cx| field.set_editable(editable, cx));
        }
    }

    fn write(&self, key: &str, value: impl Into<String>, cx: &mut App) {
        self.fields[key].update(cx, |field, cx| field.set_text(value.into(), cx));
    }

    fn value<'a>(&'a self, key: &str, cx: &'a App) -> &'a str {
        self.fields[key].read(cx).text()
    }

    fn sync(&self, preserve_name_and_hooks: bool, cx: &mut App) {
        let p = &self.profile;
        if !preserve_name_and_hooks {
            self.write("name", p.name.clone(), cx);
            self.write("before", p.hooks.before_connect.clone(), cx);
            self.write("after", p.hooks.after_disconnect.clone(), cx);
        }
        let ssh = p.ssh.as_ref();
        for (key, value) in [
            ("host", p.host.clone()),
            ("port", p.port.to_string()),
            ("database", p.database.clone()),
            ("user", p.user.clone()),
            ("ca", p.ca_file.clone()),
            ("project", p.project.clone()),
            ("billing", p.billing_project.clone()),
            ("location", p.location.clone()),
            ("max_bytes", p.max_bytes_billed.clone()),
            ("file", p.sqlite_path.clone()),
            (
                "ssh_host",
                ssh.map(|ssh| ssh.host.clone()).unwrap_or_default(),
            ),
            (
                "ssh_port",
                ssh.map(|ssh| ssh.port).unwrap_or(22).to_string(),
            ),
            (
                "ssh_user",
                ssh.map(|ssh| ssh.user.clone()).unwrap_or_default(),
            ),
            (
                "ssh_key",
                ssh.map(|ssh| ssh.identity_file.clone()).unwrap_or_default(),
            ),
        ] {
            self.write(key, value, cx);
        }
        self.write(
            "password",
            self.password_initial.clone().unwrap_or_default(),
            cx,
        );
    }

    fn read_profile(&self, cx: &App) -> Result<(Profile, Option<String>), String> {
        let val = |key| self.value(key, cx).trim().to_owned();
        let mut p = self.profile.clone();
        p.name = val("name");
        p.hooks.before_connect = self.value("before", cx).to_owned();
        p.hooks.after_disconnect = self.value("after", cx).to_owned();
        p.hooks.keep_running &= !p.hooks.before_connect.trim().is_empty();
        if p.engine.uses_password() {
            p.host = val("host");
            p.port = val("port")
                .parse()
                .map_err(|_| "Enter a port between 1 and 65535.".to_owned())?;
            p.database = val("database");
            p.user = val("user");
            p.ca_file = val("ca");
            if let Some(ssh) = &mut p.ssh {
                ssh.host = val("ssh_host");
                ssh.port = val("ssh_port")
                    .parse()
                    .map_err(|_| "Enter an SSH port between 1 and 65535.".to_owned())?;
                ssh.user = val("ssh_user");
                ssh.identity_file = val("ssh_key");
            }
        }
        if p.engine == Engine::Bigquery {
            p.project = val("project");
            p.billing_project = val("billing");
            p.location = val("location");
            p.max_bytes_billed = val("max_bytes");
        }
        if p.engine == Engine::Sqlite {
            p.sqlite_path = self.value("file", cx).to_string();
        }
        p.validate().map_err(|error| error.message)?;
        let password = self.value("password", cx);
        let secret = (p.engine.uses_password()
            && (!password.is_empty() || self.password_initial.is_some()))
        .then(|| password.to_string());
        Ok((p, secret))
    }

    fn sqlite_path(&self, path: &std::path::Path, cx: &mut App) -> Result<(), String> {
        let path = path
            .to_str()
            .ok_or("The database path contains characters Rowlark cannot read.")?;
        self.write("file", path, cx);
        if self.value("name", cx).trim().is_empty() {
            let name = std::path::Path::new(path)
                .file_stem()
                .and_then(|part| part.to_str())
                .unwrap_or(path);
            self.write("name", name, cx);
        }
        Ok(())
    }

    fn apply_uri(&mut self, cx: &mut App) -> Result<(), String> {
        let error = || {
            format!(
                "Enter a {} connection URI.",
                engine_name(self.profile.engine)
            )
        };
        let uri = url::Url::parse(self.value("uri", cx).trim()).map_err(|_| error())?;
        let port = match (self.profile.engine, uri.scheme()) {
            (Engine::Postgres, "postgres" | "postgresql") => 5432,
            (Engine::Mysql, "mysql") => 3306,
            _ => return Err(error()),
        };
        let decode = |value: &str| {
            percent_decode_str(value)
                .decode_utf8()
                .map(|s| s.into_owned())
                .map_err(|_| error())
        };
        let host = uri
            .host_str()
            .ok_or_else(error)?
            .trim_matches(['[', ']'])
            .to_string();
        let user = decode(uri.username())?;
        let database = decode(uri.path().trim_start_matches('/'))?;
        let secret = uri.password().map(decode).transpose()?.unwrap_or_default();
        let mode = uri
            .query_pairs()
            .find(|(key, _)| key == "sslmode" || key == "ssl-mode");
        if let Some((_, mode)) = mode {
            self.profile.tls = match mode.to_lowercase().as_str() {
                "disable" | "disabled" => Tls::Disabled,
                "prefer" | "preferred" => Tls::Preferred,
                "require" | "required" => Tls::Required,
                "verify-full" | "verify_identity" | "verify-identity" => Tls::Verified,
                _ => return Err("Choose the equivalent TLS mode in the form.".into()),
            };
        }
        self.write("host", host, cx);
        self.write("port", uri.port().unwrap_or(port).to_string(), cx);
        self.write("database", database, cx);
        self.write("user", user, cx);
        self.write("password", secret.clone(), cx);
        self.password_initial = Some(secret);
        self.write("uri", String::new(), cx);
        self.import_uri = false;
        Ok(())
    }
}

impl Rowlark {
    pub(super) fn open_connection(
        &mut self,
        profile: Option<Profile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = ConnectionForm::new(profile, self.palette, cx);
        for (key, label) in [
            ("name", "Name"),
            ("host", "Host"),
            ("port", "Port"),
            ("database", "Database (optional)"),
            ("user", "User"),
            ("password", "Password"),
            ("ca", "CA certificate path"),
            ("ssh_host", "SSH host"),
            ("ssh_port", "SSH port"),
            ("ssh_user", "SSH user"),
            ("ssh_key", "Private key path"),
            ("project", "Data project"),
            ("billing", "Execution project"),
            ("location", "Default location"),
            ("max_bytes", "Max billable bytes"),
            ("before", "Before-connect command"),
            ("after", "After-disconnect command"),
            ("uri", "Connection URI"),
            ("file", "Database file"),
        ] {
            form.fields[key].update(cx, |field, cx| field.set_label(label, cx));
        }
        self.connection_form = Some(form);
        self.show_dialog(Dialog::Connection, window, cx);
        if let Some(form) = &self.connection_form {
            form.fields["name"]
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
    }

    fn pick_sqlite(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chooser = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose SQLite database".into()),
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = chooser
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = entity.update(cx, |this, cx| {
                let Some(form) = &this.connection_form else {
                    return;
                };
                match outcome {
                    Ok(Some(paths)) => {
                        if let Some(path) = paths.first() {
                            this.dialog_error = form.sqlite_path(path, cx).err();
                        }
                    }
                    Ok(None) => {}
                    Err(error) => this.dialog_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_form_task(&mut self, cx: &mut Context<Self>) {
        self.dialog_busy = false;
        if let Some(form) = &self.connection_form {
            form.set_editable(true, cx);
        }
        cx.notify();
    }

    fn submit_connection(&mut self, save: bool, window: &Window, cx: &mut Context<Self>) {
        if self.dialog_busy {
            return;
        }
        let Some(form) = &mut self.connection_form else {
            return;
        };
        form.feedback = None;
        let (profile, password) = match form.read_profile(cx) {
            Ok(input) => input,
            Err(error) => {
                form.advanced = false;
                self.dialog_error = Some(error);
                cx.notify();
                return;
            }
        };
        self.dialog_busy = true;
        self.dialog_error = None;
        form.set_editable(false, cx);
        cx.notify();
        let workspace = self.desktop.workspace.clone();
        let candidate = profile.clone();
        let task = self.runtime.spawn(async move {
            if save {
                workspace.save(candidate, password).await
            } else {
                workspace.test(candidate, password).await.map(|reused| {
                    Some(
                        if reused {
                            "Connection verified using the open session’s commands."
                        } else {
                            "Connection verified."
                        }
                        .into(),
                    )
                })
            }
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update_in(cx, |this, window, cx| {
                this.finish_form_task(cx);
                match result {
                    Ok(message) if save => {
                        this.clear_connection(&profile.id);
                        let belongs = |id: &str| connection_target(id).0 == profile.id;
                        this.table_views.retain(|id, _| {
                            !this
                                .prefs
                                .tabs
                                .iter()
                                .any(|tab| tab.id() == id && belongs(tab.connection_id()))
                        });
                        if let Some(old) = this.profile(&profile.id) {
                            if old.engine != profile.engine
                                || old.postgres_server() != profile.postgres_server()
                            {
                                this.query_views
                                    .retain(|_, pane| !belongs(&pane.connection));
                            }
                            if old.engine != profile.engine {
                                this.prefs.tabs.retain(|tab| {
                                    !belongs(tab.connection_id())
                                        || matches!(tab, Tab::Query { .. })
                                });
                            } else if old.postgres_server() != profile.postgres_server() {
                                // Keep drafts and history associated with their original database.
                                let (from, to) = if profile.postgres_server() {
                                    (old.id.clone(), profile.database_id(&old.database))
                                } else {
                                    (old.database_id(&profile.database), profile.id.clone())
                                };
                                this.prefs.retarget(&from, &to);
                            }
                        }
                        this.profiles.retain(|old| old.id != profile.id);
                        this.profiles.push(profile.clone());
                        this.profiles.sort_by_key(|profile| {
                            (!profile.favorite, profile.name.to_lowercase())
                        });
                        this.ensure_visible_tab();
                        this.persist(cx);
                        this.connection_focus = this
                            .active()
                            .filter(|tab| belongs(tab.connection_id()))
                            .map_or_else(
                                || profile.id.clone(),
                                |tab| tab.connection_id().to_owned(),
                            );
                        this.ensure_connection(profile.id, cx);
                        this.close_dialog(window, cx);
                        this.notify(message.unwrap_or_else(|| "Connection saved.".into()), cx);
                    }
                    Ok(message) => {
                        if let Some(form) = &mut this.connection_form {
                            form.feedback = message;
                        }
                    }
                    Err(error) => this.dialog_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn login_google(&mut self, cx: &mut Context<Self>) {
        if self.dialog_busy {
            return;
        }
        self.dialog_busy = true;
        self.dialog_error = None;
        let desktop = self.desktop.clone();
        let task = self.runtime.spawn(async move { desktop.login_adc().await });
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update(cx, |this, cx| {
                this.finish_form_task(cx);
                match result {
                    Ok(()) => {
                        if let Some(form) = &mut this.connection_form {
                            form.feedback = Some("Google sign-in updated.".into());
                        }
                    }
                    Err(error) => this.dialog_error = Some(error),
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn delete_profile(&mut self, profile: Profile, window: &Window, cx: &mut Context<Self>) {
        if self.dialog_busy
            || self.prefs.tabs.iter().any(|tab| {
                connection_target(tab.connection_id()).0 == profile.id
                    && self.tab_busy(tab.id(), cx)
            })
        {
            return;
        }
        self.dialog_busy = true;
        let workspace = self.desktop.workspace.clone();
        let id = profile.id.clone();
        let task = self
            .runtime
            .spawn(async move { workspace.remove(&id).await });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.message));
            let _ = entity.update_in(cx, |this, window, cx| {
                this.dialog_busy = false;
                match result {
                    Ok(warning) => {
                        let id = profile.id;
                        let tabs: Vec<_> = this
                            .prefs
                            .tabs
                            .iter()
                            .filter(|tab| connection_target(tab.connection_id()).0 == id)
                            .map(|tab| tab.id().to_owned())
                            .collect();
                        for tab in tabs {
                            this.close_tab(&tab, cx);
                        }
                        this.profiles.retain(|profile| profile.id != id);
                        this.prefs
                            .saved
                            .retain(|record| connection_target(&record.connection_id).0 != id);
                        this.prefs
                            .history
                            .retain(|record| connection_target(&record.connection_id).0 != id);
                        this.clear_connection(&id);
                        this.persist(cx);
                        this.close_dialog(window, cx);
                        this.notify(warning.unwrap_or_else(|| "Connection deleted.".into()), cx);
                    }
                    Err(error) => this.dialog_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_dialog(
        &mut self,
        dialog: Dialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let (title, body, buttons) = match dialog {
            Dialog::Admin => self.render_admin(cx),
            Dialog::Connection => self.render_connection(cx),
            Dialog::Manage(profile) => self.render_manage(profile, cx),
            Dialog::Delete(profile) => self.render_delete(profile, cx),
            Dialog::Settings => self.render_settings(cx),
            Dialog::Library { saved } => self.render_library(saved, cx),
            Dialog::SaveSql { tab } => self.render_save_sql(tab, cx),
            Dialog::ConfirmSql { tab } => self.render_confirmation(tab, cx),
        };
        div()
            .id("dialog-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgba(if p.dark { 0x08070b99 } else { 0x24173566 }))
            .occlude()
            .child(
                div()
                    .id("dialog")
                    .track_focus(&self.dialog_focus)
                    .tab_group()
                    .role(Role::Dialog)
                    .aria_label(title.clone())
                    .w(px(620.))
                    .max_w(relative(0.94))
                    .max_h(px(
                        (f32::from(window.viewport_size().height) - 36.).max(350.)
                    ))
                    .flex()
                    .flex_col()
                    .bg(p.raised)
                    .rounded(px(13.))
                    .border_1()
                    .border_color(p.strong)
                    .shadow_lg()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(18.))
                            .py(px(11.))
                            .border_b_1()
                            .border_color(p.border)
                            .flex_shrink_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.))
                                    .child(title),
                            )
                            .child(
                                button("dialog-close", "×", p, false)
                                    .h(px(26.))
                                    .px(px(8.))
                                    .aria_label("Close dialog")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_dialog(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("dialog-body")
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(18.))
                            .py(px(14.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(body)
                            .when_some(self.dialog_error.clone(), |d, error| {
                                d.child(notice(error, p, true))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .flex_shrink_0()
                            .px(px(18.))
                            .py(px(11.))
                            .border_t_1()
                            .border_color(p.border)
                            .child(buttons),
                    ),
            )
    }

    fn render_connection(&self, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let p = self.palette;
        let Some(form) = &self.connection_form else {
            return (String::new(), div().into_any_element(), div());
        };
        let title = if form.existing {
            "Edit connection"
        } else {
            "New connection"
        };
        let busy = self.dialog_busy;
        let segment = div()
            .flex()
            .gap(px(3.))
            .rounded(px(7.))
            .bg(p.panel)
            .p(px(2.))
            .children([(false, "General"), (true, "Advanced")].into_iter().map(
                |(advanced, label)| {
                    button(("form-tab", usize::from(advanced)), label, p, false)
                        .h(px(28.))
                        .bg(if form.advanced == advanced {
                            p.raised
                        } else {
                            p.panel
                        })
                        .border_color(p.panel)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.dialog_busy
                                && let Some(form) = &mut this.connection_form
                            {
                                form.advanced = advanced;
                                cx.notify();
                            }
                        }))
                },
            ));
        let field = |key, label| {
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
                .child(
                    div()
                        .h(px(if matches!(key, "before" | "after") {
                            72.
                        } else {
                            33.
                        }))
                        .child(form.fields[key].clone()),
                )
        };
        let mut body = div().flex().flex_col().gap(px(9.)).child(segment);
        if form.advanced {
            body =
                body.child(field("before", "Before-connect command"))
                    .child(div().text_size(px(11.)).text_color(p.muted).child(
                        "Runs in a local Zsh login shell before Rowlark opens the database.",
                    ))
                    .child(
                        toggle(
                            "keep-running",
                            "Keep running while connected",
                            form.profile.hooks.keep_running,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.dialog_busy
                                && let Some(form) = &mut this.connection_form
                            {
                                form.profile.hooks.keep_running = !form.profile.hooks.keep_running;
                                cx.notify();
                            }
                        })),
                    )
                    .child(field("after", "After-disconnect command"))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child("Runs when the connection closes."),
                    );
        } else {
            body = body
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Engine"),
                )
                .child(
                    div().flex().gap(px(7.)).children(
                        [
                            Engine::Postgres,
                            Engine::Mysql,
                            Engine::Bigquery,
                            Engine::Sqlite,
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(index, engine)| {
                            button(("engine", index), engine_name(engine), p, false)
                                .flex_1()
                                .h(px(48.))
                                .gap(px(5.))
                                .bg(if form.profile.engine == engine {
                                    p.selected
                                } else {
                                    p.input
                                })
                                .child(engine_badge(engine, p))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.dialog_busy {
                                        return;
                                    }
                                    if let Some(form) = &mut this.connection_form
                                        && form.profile.engine != engine
                                    {
                                        let mut next = blank(engine);
                                        next.id = form.profile.id.clone();
                                        next.favorite = form.profile.favorite;
                                        next.environment = form.profile.environment.clone();
                                        next.hooks.keep_running = form.profile.hooks.keep_running;
                                        form.profile = next;
                                        form.import_uri = false;
                                        form.feedback = None;
                                        form.password_initial = None;
                                        form.sync(true, cx);
                                        this.dialog_error = None;
                                        cx.notify();
                                    }
                                }))
                        }),
                    ),
                )
                .child(div().flex().gap(px(9.)).child(field("name", "Name")).child(
                    self.connection_choices(
                        "environment",
                        "Environment",
                        title_case(&form.profile.environment),
                        [
                            ("local", "Local"),
                            ("development", "Development"),
                            ("staging", "Staging"),
                            ("production", "Production"),
                        ],
                        cx,
                    ),
                ));
            match form.profile.engine {
                Engine::Sqlite => {
                    body = body.child(
                        div()
                            .id("sqlite-file")
                            .flex()
                            .flex_col()
                            .gap(px(7.))
                            .pb(px(4.))
                            .child(field("file", "Database file"))
                            .child(
                                button("select-sqlite", "Choose SQLite file", p, false).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        if !this.dialog_busy {
                                            this.pick_sqlite(window, cx);
                                        }
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .text_size(px(11.))
                                    .child("Or drag a database here from Finder."),
                            )
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                if this.dialog_busy {
                                    return;
                                }
                                if let Some(form) = &this.connection_form
                                    && let Some(path) = paths.paths().first()
                                {
                                    this.dialog_error = form.sqlite_path(path, cx).err();
                                    cx.notify();
                                }
                            })),
                    );
                }
                Engine::Bigquery => {
                    body = body.child(div().flex().gap(px(9.)).child(field("project", "Data project")).child(field("billing", "Execution project")))
                        .child(div().flex().gap(px(9.)).child(field("location", "Default location")).child(field("max_bytes", "Max billable bytes")))
                        .child(notice("Application Default Credentials · Google Cloud CLI opens your browser when you need to sign in again.", p, false))
                        .child(button("google-signin", "Sign in with Google", p, false)
                            .on_click(cx.listener(|this, _, _, cx| this.login_google(cx))));
                }
                Engine::Postgres | Engine::Mysql => {
                    body = body
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child("Server")
                                .child(
                                    button("import-uri", "Import URI", p, false)
                                        .h(px(28.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.dialog_busy
                                                && let Some(form) = &mut this.connection_form
                                            {
                                                form.import_uri = !form.import_uri;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                        .when(form.import_uri, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(9.))
                                    .child(field("uri", "Connection URI"))
                                    .child(button("apply-uri", "Apply", p, false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if !this.dialog_busy
                                                && let Some(form) = &mut this.connection_form
                                            {
                                                this.dialog_error = form.apply_uri(cx).err();
                                                cx.notify();
                                            }
                                        }),
                                    )),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .gap(px(9.))
                                .child(field("host", "Host"))
                                .child(field("port", "Port").max_w(px(105.))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(9.))
                                .child(field("database", "Database (optional)"))
                                .child(field("user", "User")),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(9.))
                                .child(field("password", "Password"))
                                .child(
                                    self.connection_choices(
                                        "tls",
                                        "TLS",
                                        match form.profile.tls {
                                            Tls::Disabled => "Disabled",
                                            Tls::Preferred => "Preferred",
                                            Tls::Required => "Required",
                                            Tls::Verified => "Verify identity",
                                        }
                                        .into(),
                                        [
                                            ("disabled", "Disabled"),
                                            ("preferred", "Preferred"),
                                            ("required", "Required"),
                                            ("verified", "Verify identity"),
                                        ],
                                        cx,
                                    ),
                                ),
                        )
                        .child(
                            button("certificates", "Certificate and SSH tunnel", p, false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.dialog_busy
                                        && let Some(form) = &mut this.connection_form
                                    {
                                        form.certificates = !form.certificates;
                                        cx.notify();
                                    }
                                })),
                        )
                        .when(form.certificates, |d| {
                            d.child(field("ca", "CA certificate path"))
                                .child(
                                    toggle("ssh", "Use SSH tunnel", form.profile.ssh.is_some(), p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.dialog_busy
                                                && let Some(form) = &mut this.connection_form
                                            {
                                                form.profile.ssh = if form.profile.ssh.is_some() {
                                                    None
                                                } else {
                                                    Some(Ssh {
                                                        host: String::new(),
                                                        port: 22,
                                                        user: String::new(),
                                                        identity_file: String::new(),
                                                    })
                                                };
                                                cx.notify();
                                            }
                                        })),
                                )
                                .when(form.profile.ssh.is_some(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .gap(px(9.))
                                            .child(field("ssh_host", "SSH host"))
                                            .child(field("ssh_port", "SSH port")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(9.))
                                            .child(field("ssh_user", "SSH user"))
                                            .child(field("ssh_key", "Private key path")),
                                    )
                                })
                        });
                }
            }
            body = body.child(
                toggle("favorite", "Add to favorites", form.profile.favorite, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        if !this.dialog_busy
                            && let Some(form) = &mut this.connection_form
                        {
                            form.profile.favorite = !form.profile.favorite;
                            cx.notify();
                        }
                    }),
                ),
            );
        }
        let body = body.when_some(form.feedback.clone(), |d, text| {
            d.child(notice(text, p, false))
        });
        let footer =
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(px(8.))
                .child(
                    button("test-connection", "Test", p, false)
                        .when(busy, |d| d.opacity(0.5))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_connection(false, window, cx)
                        })),
                )
                .child(div().flex_1())
                .child(self.cancel_button(cx))
                .child(
                    button(
                        "save-connection",
                        if busy {
                            "Working…"
                        } else {
                            "Save connection"
                        },
                        p,
                        true,
                    )
                    .when(busy, |d| d.opacity(0.5))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.submit_connection(true, window, cx)),
                    ),
                );
        (title.into(), body.into_any_element(), footer)
    }

    fn connection_choices(
        &self,
        id: &'static str,
        label: &'static str,
        current: String,
        options: [(&'static str, &'static str); 4],
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let open = self
            .connection_form
            .as_ref()
            .is_some_and(|form| form.choices == Some(id));
        let menu = button(id, current, p, false)
            .w_full()
            .justify_between()
            .aria_label(label)
            .aria_expanded(open)
            .child(icon("chevron-down", p.muted, 13.))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.dialog_busy
                    && let Some(form) = &mut this.connection_form
                {
                    form.choices = if open { None } else { Some(id) };
                    cx.notify();
                }
            }));
        div()
            .relative()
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
            .child(menu)
            .when(open, |d| {
                d.child(
                    div().absolute().top(px(54.)).left_0().w_full().child(
                        deferred(
                            anchored().snap_to_window().child(
                                div()
                                    .id((
                                        "connection-options",
                                        if id == "tls" { 0_usize } else { 1_usize },
                                    ))
                                    .role(Role::Menu)
                                    .flex()
                                    .flex_col()
                                    .w(px(180.))
                                    .gap(px(2.))
                                    .p(px(4.))
                                    .border_1()
                                    .border_color(p.strong)
                                    .bg(p.raised)
                                    .rounded(px(7.))
                                    .shadow_md()
                                    .children(options.into_iter().map(|(value, label)| {
                                        button(value, label, p, false)
                                            .role(Role::MenuItem)
                                            .h(px(28.))
                                            .w_full()
                                            .justify_start()
                                            .border_color(p.raised)
                                            .bg(p.raised)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(form) = &mut this.connection_form {
                                                    if id == "environment" {
                                                        form.profile.environment = value.to_owned();
                                                    } else {
                                                        form.profile.tls = match value {
                                                            "disabled" => Tls::Disabled,
                                                            "preferred" => Tls::Preferred,
                                                            "required" => Tls::Required,
                                                            _ => Tls::Verified,
                                                        };
                                                    }
                                                    form.choices = None;
                                                    cx.notify();
                                                }
                                            }))
                                    })),
                            ),
                        )
                        .priority(3),
                    ),
                )
            })
    }

    fn cancel_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        button("dialog-cancel", "Cancel", self.palette, false)
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
    }

    fn render_manage(&self, profile: Profile, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let p = self.palette;
        let id = profile.id.clone();
        let online = self.online(&id);
        let edit = profile.clone();
        let delete = profile.clone();
        let desc = format!(
            "{} · {}",
            engine_name(profile.engine),
            title_case(&profile.environment)
        );
        (
            profile.name,
            div()
                .flex()
                .flex_col()
                .gap(px(9.))
                .child(desc)
                .child(
                    button(
                        "toggle-connection",
                        if online { "Disconnect" } else { "Connect" },
                        p,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if online {
                            this.disconnect(id.clone(), cx);
                        } else {
                            this.ensure_connection(id.clone(), cx);
                        }
                        this.close_dialog(window, cx);
                    })),
                )
                .child(
                    button("edit-connection", "Edit connection", p, false).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.open_connection(Some(edit.clone()), window, cx)
                        },
                    )),
                )
                .child(
                    button("delete-connection", "Delete connection", p, false)
                        .text_color(p.red)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_dialog(Dialog::Delete(delete.clone()), window, cx)
                        })),
                )
                .into_any_element(),
            div()
                .flex()
                .flex_1()
                .justify_end()
                .child(self.cancel_button(cx)),
        )
    }

    fn render_delete(&self, profile: Profile, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let text = format!(
            "Remove {} and its saved credentials from Rowlark?",
            profile.name
        );
        let p = self.palette;
        (
            "Delete connection".into(),
            notice(text, p, true).into_any_element(),
            div()
                .flex()
                .flex_1()
                .justify_end()
                .gap(px(8.))
                .child(self.cancel_button(cx))
                .child(
                    button("confirm-delete", "Delete connection", p, false)
                        .text_color(p.red)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_profile(profile.clone(), window, cx)
                        })),
                ),
        )
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let p = self.palette;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child("Appearance")
            .child(
                div().flex().gap(px(6.)).children(
                    [
                        (Theme::System, "System"),
                        (Theme::Light, "Light"),
                        (Theme::Dark, "Dark"),
                    ]
                    .into_iter()
                    .map(|(theme, label)| {
                        button(label, label, p, self.prefs.theme == theme).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.set_theme(theme, window, cx)
                            }),
                        )
                    }),
                ),
            )
            .child(
                toggle(
                    "history-enabled",
                    "Keep SQL history",
                    self.prefs.history_enabled,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.history_enabled = !this.prefs.history_enabled;
                    this.persist(cx);
                    cx.notify();
                })),
            );
        (
            "Settings".into(),
            body.into_any_element(),
            div().flex().flex_1().justify_end().child(
                button("settings-done", "Done", p, true)
                    .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
            ),
        )
    }

    fn render_library(&self, saved: bool, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let p = self.palette;
        let records = if saved {
            &self.prefs.saved
        } else {
            &self.prefs.history
        };
        let title = if saved {
            "Saved queries"
        } else {
            "SQL history"
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .when(records.is_empty(), |d| {
                d.child(empty(
                    "No queries yet",
                    if saved {
                        "Saved SQL appears here."
                    } else {
                        "Run SQL to add it to your history."
                    },
                    p,
                ))
            })
            .children(records.iter().map(|record| {
                let open = record.clone();
                let remove = record.id.clone();
                let name = self
                    .profile(&record.connection_id)
                    .map(|p| match connection_target(&record.connection_id).1 {
                        Some(db) => format!("{} · {db}", p.name),
                        None => p.name,
                    })
                    .unwrap_or_else(|| "Connection unavailable".into());
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(p.border)
                    .py(px(5.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_ellipsis()
                                    .child(record.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .text_ellipsis()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_family("Menlo")
                                    .text_ellipsis()
                                    .child(record.sql.replace('\n', " ")),
                            ),
                    )
                    .child(
                        button(
                            SharedString::from(format!("open-record:{}", record.id.clone())),
                            if self.base_profile(&record.connection_id).is_some() {
                                "Open"
                            } else {
                                "Copy SQL"
                            },
                            p,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.profile(&open.connection_id).is_none() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        open.sql.clone(),
                                    ));
                                    this.notify("SQL copied.", cx);
                                } else {
                                    this.close_dialog(window, cx);
                                    this.open_query(
                                        Some(open.connection_id.clone()),
                                        Some((open.title.clone(), open.sql.clone(), None)),
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )),
                    )
                    .when(saved, |d| {
                        d.child(
                            button(
                                SharedString::from(format!("remove-record:{}", record.id.clone())),
                                "",
                                p,
                                false,
                            )
                            .child(icon("trash-2", p.muted, 14.))
                            .aria_label("Delete saved query")
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.prefs.saved.retain(|record| record.id != remove);
                                    this.persist(cx);
                                    cx.notify();
                                },
                            )),
                        )
                    })
            }));
        (
            title.into(),
            body.into_any_element(),
            div()
                .flex()
                .flex_1()
                .justify_end()
                .child(self.cancel_button(cx)),
        )
    }

    fn render_save_sql(&self, tab: String, cx: &mut Context<Self>) -> (String, AnyElement, Div) {
        let p = self.palette;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child("Name")
            .child(div().h(px(33.)).child(self.saved_title.clone()));
        let footer = div()
            .flex()
            .flex_1()
            .justify_end()
            .gap(px(8.))
            .child(self.cancel_button(cx))
            .child(
                button("confirm-save-sql", "Save query", p, true).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let title = this.saved_title.read(cx).text().trim().to_owned();
                        if title.is_empty() {
                            return;
                        }
                        if let Some(Tab::Query {
                            connection_id, sql, ..
                        }) = this.prefs.tabs.iter().find(|item| item.id() == tab)
                        {
                            this.prefs.saved.insert(
                                0,
                                QueryRecord {
                                    id: Uuid::new_v4().to_string(),
                                    connection_id: connection_id.clone(),
                                    sql: sql.clone(),
                                    title,
                                    date: chrono::Utc::now().timestamp_millis(),
                                },
                            );
                            this.persist(cx);
                            this.close_dialog(window, cx);
                            this.notify("Query saved.", cx);
                        }
                    },
                )),
            );
        ("Save query".into(), body.into_any_element(), footer)
    }
}

fn toggle(id: &'static str, label: &'static str, checked: bool, p: Palette) -> Stateful<Div> {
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
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .child(
            div()
                .size(px(15.))
                .rounded(px(3.))
                .border_1()
                .border_color(p.strong)
                .bg(if checked { p.primary } else { p.input })
                .text_color(p.accent_on)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.))
                .child(if checked { "✓" } else { "" }),
        )
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::{Engine, blank, connection_target};

    #[test]
    fn postgres_database_is_optional_and_database_names_round_trip() {
        let mut profile = blank(Engine::Postgres);
        profile.name = "Server".into();
        assert!(profile.postgres_server());
        profile.validate().unwrap();
        let name = "sales/US: 2026";
        let target = profile.database_id(name);
        assert_eq!(
            connection_target(&target),
            (profile.id.as_str(), Some(name))
        );
        assert_eq!(connection_target(&profile.id), (profile.id.as_str(), None));
        profile.database = name.into();
        assert!(!profile.postgres_server());
        profile.validate().unwrap();
        profile.user.clear();
        assert!(profile.validate().is_err());
        assert!(!blank(Engine::Mysql).postgres_server());
    }
}
