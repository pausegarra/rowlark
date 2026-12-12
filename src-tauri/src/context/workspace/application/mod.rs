use std::{collections::HashMap, sync::Arc};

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

type Sessions = HashMap<String, (Profile, Arc<dyn Connector>)>;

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

    pub async fn connect(&self, id: &str) -> Result<Vec<Namespace>> {
        let (profile, password) = self.profiles.get(id).await?;
        let connector = self.opener.open(&profile, &password).await?;
        let namespaces = connector.namespaces().await?;
        let mut sessions = self.sessions.write().await;
        let (current_profile, current_password) = self.profiles.get(id).await?;
        if profile != current_profile || password != current_password {
            return Err(Failure::new(
                "changed",
                "The connection profile changed. Reconnect to continue.",
            ));
        }
        sessions.insert(id.into(), (profile, connector));
        Ok(namespaces)
    }

    pub async fn disconnect(&self, id: &str) {
        self.sessions.write().await.remove(id);
    }

    pub async fn session(&self, id: &str) -> Result<Arc<dyn Connector>> {
        self.sessions
            .read()
            .await
            .get(id)
            .map(|(_, connector)| connector.clone())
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
            let (profile, session) = sessions.get(id).ok_or_else(|| {
                Failure::new("disconnected", "Connect to the database to continue.")
            })?;
            if (profile.environment == "production" || matches!(change, RowChange::Delete))
                && !confirmed
            {
                return Err(Failure::new(
                    "confirmation",
                    "Confirm the row change to continue.",
                ));
            }
            session.clone()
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
            let (profile, session) = sessions.get(id).ok_or_else(|| {
                Failure::new("disconnected", "Connect to the database to continue.")
            })?;
            if profile.environment == "production" && !confirmed {
                return Err(Failure::new(
                    "confirmation",
                    "Confirm before running this query in production.",
                ));
            }
            session.clone()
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
