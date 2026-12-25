pub mod agent_queries;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

use async_trait::async_trait;
use tokio::sync::{watch, Mutex, OwnedMutexGuard, RwLock, RwLockReadGuard};

use super::domain::*;

#[async_trait]
pub trait Profiles: Send + Sync {
    async fn list(&self) -> Result<Vec<Profile>>;
    async fn get(&self, id: &str) -> Result<(Profile, String)>;
    async fn save(&self, profile: Profile, password: Option<String>) -> Result<()>;
    async fn remove(&self, id: &str) -> Result<()>;
}

#[async_trait]
pub trait OpenConnection: Send + Sync {
    async fn open(&self, profile: &Profile, password: &str) -> Result<Arc<dyn Connector>>;
    async fn before_connect(
        &self,
        profile: &Profile,
        shutdown: watch::Receiver<bool>,
    ) -> Result<Option<Box<dyn RunningCommand>>>;
    async fn after_disconnect(&self, profile: &Profile) -> Result<()>;
}

#[async_trait]
pub trait RunningCommand: Send + Sync {
    fn is_running(&self) -> bool;
    async fn stop(self: Box<Self>);
}

struct Session {
    profile: Profile,
    connector: Arc<dyn Connector>,
    process: Option<Box<dyn RunningCommand>>,
    databases: HashMap<String, Arc<dyn Connector>>,
    desktop_open: bool,
    agent_leases: HashSet<String>,
}

impl Session {
    fn is_open(&self) -> bool {
        self.desktop_open || !self.agent_leases.is_empty()
    }

    fn check_process(&self) -> Result<()> {
        if self
            .process
            .as_ref()
            .is_some_and(|process| !process.is_running())
        {
            return Err(Failure::new(
                "beforeConnect",
                "The background command stopped. Disconnect, then reconnect to restart it.",
            ));
        }
        Ok(())
    }
}

type Sessions = HashMap<String, Session>;

type Operations = HashMap<String, (Arc<dyn Connector>, Arc<Operation>)>;

pub struct Workspace {
    profiles: Box<dyn Profiles>,
    opener: Box<dyn OpenConnection>,
    sessions: RwLock<Sessions>,
    lifecycle: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    lifecycle_gate: RwLock<()>,
    shutdown_requested: watch::Sender<bool>,
    in_flight: RwLock<Operations>,
    schema_change: Mutex<()>,
}

impl Workspace {
    pub fn new(profiles: Box<dyn Profiles>, opener: Box<dyn OpenConnection>) -> Self {
        Self {
            profiles,
            opener,
            sessions: RwLock::default(),
            lifecycle: Mutex::default(),
            lifecycle_gate: RwLock::default(),
            shutdown_requested: watch::Sender::new(false),
            in_flight: RwLock::default(),
            schema_change: Mutex::default(),
        }
    }

    pub async fn list(&self) -> Result<Vec<Profile>> {
        self.profiles.list().await
    }

    async fn lock_connection(
        &self,
        id: &str,
    ) -> Result<(RwLockReadGuard<'_, ()>, OwnedMutexGuard<()>)> {
        let lifecycle_gate = self.lifecycle_gate.read().await;
        let lock = {
            let mut lifecycle = self.lifecycle.lock().await;
            lifecycle.retain(|_, lock| lock.strong_count() > 0);
            match lifecycle.get(id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(Mutex::new(()));
                    lifecycle.insert(id.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        let guard = lock.lock_owned().await;
        if *self.shutdown_requested.borrow() {
            return Err(Failure::new("shutdown", "Rowlark is quitting."));
        }
        Ok((lifecycle_gate, guard))
    }

    pub async fn save(&self, profile: Profile, password: Option<String>) -> Result<Option<String>> {
        profile.validate()?;
        let id = profile.id.clone();
        let _lock = self.lock_connection(&id).await?;
        if profile.engine == Engine::Sqlite && profile.hooks.before_connect.trim().is_empty() {
            self.opener.open(&profile, "").await?;
        }
        self.profiles.save(profile, password).await?;
        Ok(self.invalidate_connection(&id).await)
    }

    pub async fn remove(&self, id: &str) -> Result<Option<String>> {
        let _lock = self.lock_connection(id).await?;
        self.profiles.remove(id).await?;
        Ok(self.invalidate_connection(id).await)
    }

    async fn invalidate_connection(&self, id: &str) -> Option<String> {
        let session = self.sessions.write().await.remove(id);
        self.close_session(session)
            .await
            .err()
            .map(|error| error.message)
    }

    pub async fn test(&self, profile: Profile, password: Option<String>) -> Result<bool> {
        profile.validate()?;
        let _lock = self.lock_connection(&profile.id).await?;
        let existing = match (profile.engine.uses_password(), password) {
            (false, _) => String::new(),
            (true, Some(password)) => password,
            (true, None) => match self.profiles.get(&profile.id).await {
                Ok((_, password)) => password,
                Err(error) if error.code == "notFound" => String::new(),
                Err(error) => return Err(error),
            },
        };
        let reuse_hooks = {
            let sessions = self.sessions.read().await;
            let reusable = sessions.get(&profile.id).filter(|session| {
                !session.profile.hooks.is_empty()
                    && session.profile.hooks.before_connect == profile.hooks.before_connect
                    && session.profile.hooks.keep_running == profile.hooks.keep_running
                    && (!profile.hooks.keep_running
                        || (session.profile.engine == profile.engine
                            && session.profile.host == profile.host
                            && session.profile.port == profile.port
                            && session.profile.ssh == profile.ssh))
            });
            reusable.map(Session::check_process).transpose()?.is_some()
        };
        if reuse_hooks {
            self.opener
                .open(&profile, &existing)
                .await?
                .namespaces()
                .await?;
            return Ok(true);
        }
        let session = self.open_session(profile, &existing).await?;
        let result = session.connector.namespaces().await;
        let cleanup = self.close_session(Some(session)).await;
        with_cleanup(result.map(|_| false), cleanup)
    }

    async fn open_session(&self, profile: Profile, password: &str) -> Result<Session> {
        let process = self
            .opener
            .before_connect(&profile, self.shutdown_requested.subscribe())
            .await?;
        let connector = match self.opener.open(&profile, password).await {
            Ok(connector) => connector,
            Err(error) => {
                return with_cleanup(Err(error), self.cleanup(&profile, process).await);
            }
        };
        Ok(Session {
            profile,
            connector,
            process,
            databases: HashMap::new(),
            desktop_open: false,
            agent_leases: HashSet::new(),
        })
    }

    async fn cleanup(
        &self,
        profile: &Profile,
        process: Option<Box<dyn RunningCommand>>,
    ) -> Result<()> {
        let result = self.opener.after_disconnect(profile).await;
        if let Some(process) = process {
            process.stop().await;
        }
        result
    }

    async fn close_session(&self, session: Option<Session>) -> Result<()> {
        if let Some(Session {
            profile,
            connector,
            process,
            ..
        }) = session
        {
            drop(connector);
            self.cleanup(&profile, process).await?;
        }
        Ok(())
    }

    pub async fn connect(&self, id: &str) -> Result<Vec<Namespace>> {
        let (id, database) = connection_target(id);
        let _lock = self.lock_connection(id).await?;
        if let Some(database) = database {
            let (server, existing) = {
                let sessions = self.sessions.read().await;
                let session = sessions
                    .get(id)
                    .filter(|s| s.desktop_open && s.profile.postgres_server())
                    .ok_or_else(|| Failure::new("disconnected", "Connect to the server first."))?;
                session.check_process()?;
                (
                    session.connector.clone(),
                    session.databases.get(database).cloned(),
                )
            };
            if let Some(connector) = existing {
                return connector.namespaces().await;
            }
            let connector = server.open_database(database).await?;
            let schemas = connector.namespaces().await?;
            self.sessions
                .write()
                .await
                .get_mut(id)
                .unwrap()
                .databases
                .insert(database.to_owned(), connector);
            return Ok(schemas);
        }
        let existing = self
            .sessions
            .read()
            .await
            .get(id)
            .map(|session| {
                session.check_process()?;
                Ok(session.connector.clone())
            })
            .transpose()?;
        if let Some(connector) = existing {
            let namespaces = connector.namespaces().await?;
            self.sessions
                .write()
                .await
                .get_mut(id)
                .unwrap()
                .desktop_open = true;
            return Ok(namespaces);
        }
        let (profile, password) = self.profiles.get(id).await?;
        let mut session = self.open_session(profile, &password).await?;
        let namespaces = match session.connector.namespaces().await {
            Ok(namespaces) => namespaces,
            Err(error) => return with_cleanup(Err(error), self.close_session(Some(session)).await),
        };
        session.desktop_open = true;
        self.sessions.write().await.insert(id.to_owned(), session);
        Ok(namespaces)
    }

    pub async fn disconnect(&self, id: &str) -> Result<()> {
        let _lock = self.lock_connection(id).await?;
        let session = self
            .release_connection(id, |session| {
                session.databases.clear();
                session.desktop_open = false;
            })
            .await;
        self.close_session(session).await
    }

    async fn release_connection(
        &self,
        id: &str,
        release: impl FnOnce(&mut Session),
    ) -> Option<Session> {
        let mut sessions = self.sessions.write().await;
        let session = sessions.get_mut(id)?;
        release(session);
        if session.is_open() {
            None
        } else {
            sessions.remove(id)
        }
    }

    pub async fn shutdown(&self) {
        self.shutdown_requested.send_replace(true);
        let _gate = self.lifecycle_gate.write().await;
        let sessions = std::mem::take(&mut *self.sessions.write().await);
        futures_util::future::join_all(sessions.into_values().map(|session| async {
            if let Err(error) = self.close_session(Some(session)).await {
                eprintln!("{}", error.message);
            }
        }))
        .await;
    }

    async fn desktop_target(&self, id: &str) -> Result<(Arc<dyn Connector>, bool)> {
        let (root, database) = connection_target(id);
        let sessions = self.sessions.read().await;
        let session = sessions
            .get(root)
            .filter(|session| session.desktop_open)
            .ok_or_else(|| Failure::new("disconnected", "Connect to the database to continue."))?;
        session.check_process()?;
        let connector = match database {
            Some(name) => session
                .databases
                .get(name)
                .ok_or_else(|| Failure::new("disconnected", "Reconnect to this database."))?,
            None if session.profile.postgres_server() => {
                return Err(Failure::new("validation", "Select a database first."));
            }
            None => &session.connector,
        };
        Ok((
            connector.clone(),
            session.profile.environment == "production",
        ))
    }

    async fn admin_connector(&self, id: &str) -> Result<Arc<dyn Connector>> {
        let sessions = self.sessions.read().await;
        let session = sessions
            .get(id)
            .filter(|s| s.desktop_open && s.profile.engine == Engine::Postgres)
            .ok_or_else(|| Failure::new("disconnected", "Connect to PostgreSQL first."))?;
        session.check_process()?;
        Ok(session.connector.clone())
    }

    pub async fn pg_catalog(&self, id: &str, editor: &admin::PgEditor) -> Result<admin::PgCatalog> {
        self.admin_connector(id).await?.pg_catalog(editor).await
    }

    pub async fn pg_apply(
        &self,
        id: &str,
        catalog: &admin::PgCatalog,
        draft: &admin::PgDraft,
        password: &str,
        remove: bool,
        reviewed: &str,
    ) -> Result<()> {
        let _lock = self.lock_connection(id).await?;
        let connector = self.admin_connector(id).await?;
        let plan = draft.plan(catalog, password, remove)?;
        if plan.preview() != reviewed {
            return Err(Failure::new(
                "stale",
                "Review the updated SQL before applying changes.",
            ));
        }
        if let admin::PgEditor::Database(Some(old)) = &draft.editor
            && (remove || *old != draft.name)
        {
            let child = self
                .sessions
                .write()
                .await
                .get_mut(id)
                .unwrap()
                .databases
                .remove(old);
            if let Some(child) = child {
                child.close_database().await;
            }
        }
        connector
            .pg_apply(&draft.editor, catalog, &plan, password)
            .await
    }

    pub async fn session(&self, id: &str) -> Result<Arc<dyn Connector>> {
        Ok(self.desktop_target(id).await?.0)
    }

    pub async fn objects(&self, id: &str, namespace: &Namespace) -> Result<Vec<Object>> {
        self.session(id).await?.objects(namespace).await
    }

    pub async fn design(&self, id: &str, object: &Object) -> Result<Design> {
        let mut design = self.session(id).await?.design(object).await?;
        design.revision = design.revision();
        Ok(design)
    }

    pub async fn preview_schema(
        &self,
        id: &str,
        object: &Object,
        change: &SchemaChange,
    ) -> Result<SchemaPreview> {
        self.session(id).await?.preview_schema(object, change).await
    }

    pub async fn browse(&self, id: &str, object: &Object, options: Browse) -> Result<Page> {
        self.session(id).await?.browse(object, options).await
    }

    pub async fn estimate(&self, id: &str, sql: &str, location: Option<&str>) -> Result<Estimate> {
        self.session(id).await?.estimate(sql, location).await
    }

    pub async fn apply_schema(
        &self,
        id: &str,
        object: &Object,
        change: &SchemaChange,
        approved: &SchemaPreview,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed {
            return Err(Failure::new(
                "confirmation",
                "Confirm the SQL before changing the table structure.",
            ));
        }
        let _guard = self.schema_change.lock().await;
        self.session(id)
            .await?
            .apply_schema(object, change, approved)
            .await
    }

    pub async fn mutate_row(
        &self,
        id: &str,
        object: &Object,
        key: &[String],
        change: &RowChange,
        confirmed: bool,
    ) -> Result<()> {
        let (session, production) = self.desktop_target(id).await?;
        if (production || matches!(change, RowChange::Delete)) && !confirmed {
            return Err(Failure::new(
                "confirmation",
                "Confirm the row change to continue.",
            ));
        }

        session.mutate_row(object, key, change).await
    }

    pub async fn run(
        &self,
        id: &str,
        operation_id: String,
        sql: &str,
        location: Option<&str>,
        confirmed: bool,
    ) -> Result<Page> {
        if sql.trim().is_empty() {
            return Err(Failure::new("validation", "Enter a SQL query."));
        }
        let (session, production) = self.desktop_target(id).await?;
        if production && !confirmed {
            return Err(Failure::new(
                "confirmation",
                "Confirm before running this query in production.",
            ));
        }

        let operation = Arc::new(Operation::default());
        {
            let mut in_flight = self.in_flight.write().await;
            if in_flight.contains_key(&operation_id) {
                return Err(Failure::new(
                    "busy",
                    "A query is already running in this tab.",
                ));
            }
            in_flight.insert(operation_id.clone(), (session.clone(), operation.clone()));
        }
        let result = session.query(sql, location, &operation).await;
        self.in_flight.write().await.remove(&operation_id);
        result
    }

    pub async fn cancel(&self, id: &str) -> Result<()> {
        let (session, operation) = self
            .in_flight
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| Failure::new("cancel", "The query has already ended."))?;
        let target = operation.target.lock().await;
        let target = target.as_ref().ok_or_else(|| {
            Failure::new(
                "cancel",
                "The query is still starting or has already ended.",
            )
        })?;
        session.cancel(target).await
    }
}

pub(super) fn with_cleanup<T>(result: Result<T>, cleanup: Result<()>) -> Result<T> {
    match (result, cleanup) {
        (Ok(value), cleanup) => cleanup.map(|()| value),
        (Err(mut error), Err(cleanup)) => {
            error.message.push_str(&format!("\n{}", cleanup.message));
            Err(error)
        }
        (Err(error), Ok(())) => Err(error),
    }
}
