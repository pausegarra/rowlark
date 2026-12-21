use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use uuid::Uuid;

use super::{
    super::domain::{Connector, Engine, Failure, Operation, Page, Profile, Result},
    Workspace,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnection {
    id: String,
    name: String,
    engine: Engine,
    environment: String,
    is_open: bool,
}

#[async_trait]
pub trait ApproveAgentQuery: Send + Sync {
    async fn approve(&self, profile: &Profile, sql: &str, location: Option<&str>) -> bool;
}

impl Workspace {
    pub async fn agent_connections(&self) -> Result<Vec<AgentConnection>> {
        let sessions = self.sessions.read().await;
        let mut connections: Vec<_> = self
            .profiles
            .list()
            .await?
            .into_iter()
            .map(|profile| AgentConnection {
                is_open: sessions.contains_key(&profile.id),
                id: profile.id,
                name: profile.name,
                engine: profile.engine,
                environment: profile.environment,
            })
            .collect();
        connections.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(connections)
    }

    pub async fn open_agent_connection(&self, id: &str) -> Result<String> {
        let _lock = self.lock_connection(id).await?;
        let lease = Uuid::new_v4().simple().to_string();
        {
            let mut sessions = self.sessions.write().await;
            if let Some(session) = sessions.get_mut(id) {
                session.check_process()?;
                session.agent_leases.insert(lease.clone());
                return Ok(lease);
            }
        }

        let (profile, password) = self.profiles.get(id).await?;
        let mut session = self.open_session(profile, &password).await?;
        session.agent_leases.insert(lease.clone());
        self.sessions.write().await.insert(id.to_owned(), session);
        Ok(lease)
    }

    pub async fn close_agent_connection(&self, id: &str, lease: &str) -> Result<bool> {
        let _lock = self.lock_connection(id).await?;
        let session = self
            .release_connection(id, |session| {
                session.agent_leases.remove(lease);
            })
            .await;
        self.close_session(session).await?;
        Ok(self.sessions.read().await.contains_key(id))
    }

    async fn agent_session(
        &self,
        id: &str,
        lease: Option<&str>,
    ) -> Result<(Profile, Arc<dyn Connector>)> {
        let sessions = self.sessions.read().await;
        let session = sessions
            .get(id)
            .filter(|session| {
                lease.map_or(session.desktop_open, |lease| {
                    session.agent_leases.contains(lease)
                })
            })
            .ok_or_else(|| {
                Failure::new(
                    "disconnected",
                    "Call open_connection before running this query.",
                )
            })?;
        session.check_process()?;
        Ok((session.profile.clone(), session.connector.clone()))
    }

    pub async fn execute_agent_query(
        &self,
        id: &str,
        lease: Option<&str>,
        sql: &str,
        location: Option<&str>,
        approval: &dyn ApproveAgentQuery,
    ) -> Result<Page> {
        if sql.trim().is_empty() {
            return Err(Failure::new("validation", "Enter a SQL query."));
        }
        let (profile, session) = self.agent_session(id, lease).await?;
        if profile.environment == "production" {
            if !approval.approve(&profile, sql, location).await {
                return Err(Failure::new(
                    "confirmation",
                    "The production query was not approved in Rowlark.",
                ));
            }
            if !Arc::ptr_eq(&session, &self.agent_session(id, lease).await?.1) {
                return Err(Failure::new(
                    "changed",
                    "The connection changed during approval.",
                ));
            }
        }
        session.query(sql, location, &Operation::default()).await
    }
}
