pub mod agent_queries;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock};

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
}

struct Session {
    profile: Profile,
    connector: Arc<dyn Connector>,
    desktop_open: bool,
    agent_leases: HashSet<String>,
}

impl Session {
    fn is_open(&self) -> bool {
        self.desktop_open || !self.agent_leases.is_empty()
    }
}

struct PendingConnection {
    profile: Profile,
    password: String,
    connector: Arc<dyn Connector>,
}

type Sessions = HashMap<String, Session>;

type Operations = HashMap<String, (Arc<dyn Connector>, Arc<Operation>)>;

pub struct Workspace {
    profiles: Box<dyn Profiles>,
    opener: Box<dyn OpenConnection>,
    sessions: RwLock<Sessions>,
    in_flight: RwLock<Operations>,
    schema_change: Mutex<()>,
}

impl Workspace {
    pub fn new(profiles: Box<dyn Profiles>, opener: Box<dyn OpenConnection>) -> Self {
        Self {
            profiles,
            opener,
            sessions: RwLock::default(),
            in_flight: RwLock::default(),
            schema_change: Mutex::default(),
        }
    }

    pub async fn list(&self) -> Result<Vec<Profile>> {
        self.profiles.list().await
    }

    pub async fn save(&self, profile: Profile, password: Option<String>) -> Result<()> {
        profile.validate()?;
        if profile.engine == Engine::Sqlite {
            self.opener.open(&profile, "").await?;
        }
        let mut sessions = self.sessions.write().await;
        self.profiles.save(profile.clone(), password).await?;
        sessions.remove(&profile.id);
        Ok(())
    }

    pub async fn remove(&self, id: &str) -> Result<()> {
        let mut sessions = self.sessions.write().await;
        self.profiles.remove(id).await?;
        sessions.remove(id);
        Ok(())
    }

    pub async fn test(&self, profile: Profile, password: Option<String>) -> Result<()> {
        profile.validate()?;
        let existing = match (profile.engine.uses_password(), password) {
            (false, _) => String::new(),
            (true, Some(password)) => password,
            (true, None) => match self.profiles.get(&profile.id).await {
                Ok((_, password)) => password,
                Err(error) if error.code == "notFound" => String::new(),
                Err(error) => return Err(error),
            },
        };
        self.opener
            .open(&profile, &existing)
            .await?
            .namespaces()
            .await?;
        Ok(())
    }

    async fn prepare_connection(&self, id: &str) -> Result<PendingConnection> {
        let (profile, password) = self.profiles.get(id).await?;
        let existing = self
            .sessions
            .read()
            .await
            .get(id)
            .filter(|session| session.profile == profile)
            .map(|session| session.connector.clone());
        let connector = match existing {
            Some(connector) => connector,
            None => self.opener.open(&profile, &password).await?,
        };
        Ok(PendingConnection {
            profile,
            password,
            connector,
        })
    }

    async fn register_connection(
        &self,
        pending: PendingConnection,
        register: impl FnOnce(&mut Session),
    ) -> Result<()> {
        let mut sessions = self.sessions.write().await;
        let (current_profile, current_password) = self.profiles.get(&pending.profile.id).await?;
        if pending.profile != current_profile || pending.password != current_password {
            return Err(Failure::new(
                "changed",
                "The connection profile changed. Reconnect to continue.",
            ));
        }
        let session = sessions
            .entry(pending.profile.id.clone())
            .or_insert_with(|| Session {
                profile: pending.profile,
                connector: pending.connector,
                desktop_open: false,
                agent_leases: HashSet::new(),
            });
        register(session);
        Ok(())
    }

    pub async fn connect(&self, id: &str) -> Result<Vec<Namespace>> {
        let pending = self.prepare_connection(id).await?;
        let namespaces = pending.connector.namespaces().await?;
        self.register_connection(pending, |session| session.desktop_open = true)
            .await?;
        Ok(namespaces)
    }

    pub async fn disconnect(&self, id: &str) {
        let mut sessions = self.sessions.write().await;
        if let Some(session) = sessions.get_mut(id) {
            session.desktop_open = false;
            if !session.is_open() {
                sessions.remove(id);
            }
        }
    }

    pub async fn session(&self, id: &str) -> Result<Arc<dyn Connector>> {
        self.sessions
            .read()
            .await
            .get(id)
            .filter(|session| session.desktop_open)
            .map(|session| session.connector.clone())
            .ok_or_else(|| Failure::new("disconnected", "Connect to the database to continue."))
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
        let session = {
            let sessions = self.sessions.read().await;
            let session = sessions
                .get(id)
                .filter(|session| session.desktop_open)
                .ok_or_else(|| {
                    Failure::new("disconnected", "Connect to the database to continue.")
                })?;
            if (session.profile.environment == "production" || matches!(change, RowChange::Delete))
                && !confirmed
            {
                return Err(Failure::new(
                    "confirmation",
                    "Confirm the row change to continue.",
                ));
            }
            session.connector.clone()
        };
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
        let session = {
            let sessions = self.sessions.read().await;
            let session = sessions
                .get(id)
                .filter(|session| session.desktop_open)
                .ok_or_else(|| {
                    Failure::new("disconnected", "Connect to the database to continue.")
                })?;
            if session.profile.environment == "production" && !confirmed {
                return Err(Failure::new(
                    "confirmation",
                    "Confirm before running this query in production.",
                ));
            }
            session.connector.clone()
        };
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
