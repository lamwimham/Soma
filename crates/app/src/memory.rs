use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryItem, MemoryItemError, MemoryKind, MemoryMatch, MemoryProvenance, MemoryQuery,
    MemoryQueryError, MemoryStore, MemoryStoreError,
};
use chrono::{DateTime, Utc};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MemoryServiceError {
    #[error(transparent)]
    Item(#[from] MemoryItemError),
    #[error(transparent)]
    Query(#[from] MemoryQueryError),
    #[error(transparent)]
    Store(#[from] MemoryStoreError),
}

pub struct MemoryService<'a> {
    store: &'a dyn MemoryStore,
}

impl<'a> MemoryService<'a> {
    pub fn new(store: &'a dyn MemoryStore) -> Self {
        Self { store }
    }

    pub async fn capture(
        &self,
        agent_did: AgentDid,
        kind: MemoryKind,
        content: String,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let item = MemoryItem::new(agent_did, kind, content, provenance, source_ref, now)?;
        self.store.upsert(item.clone()).await?;
        Ok(item)
    }

    pub async fn search(
        &self,
        agent_did: &AgentDid,
        query: MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, MemoryServiceError> {
        Ok(self.store.search(agent_did, &query).await?)
    }

    pub async fn inspect(
        &self,
        agent_did: &AgentDid,
        memory_id: agent_core::memory::MemoryId,
    ) -> Result<MemoryItem, MemoryServiceError> {
        Ok(self.store.get(agent_did, memory_id).await?)
    }

    pub async fn delete(
        &self,
        agent_did: &AgentDid,
        memory_id: agent_core::memory::MemoryId,
    ) -> Result<(), MemoryServiceError> {
        Ok(self.store.delete(agent_did, memory_id).await?)
    }
}
