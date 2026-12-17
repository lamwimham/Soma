use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::identity::AgentDid;

pub const MAX_MEMORY_QUERY_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MemoryId(Uuid);

impl MemoryId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for MemoryId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for MemoryId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<MemoryId> for Uuid {
    fn from(value: MemoryId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
    Knowledge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum MemoryProvenance {
    UserAuthored,
    AgentConfirmed,
    Imported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub memory_id: MemoryId,
    pub agent_did: AgentDid,
    pub kind: MemoryKind,
    pub content: String,
    pub provenance: MemoryProvenance,
    pub source_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryItemError {
    #[error("memory content cannot be empty")]
    EmptyContent,
    #[error("memory source reference cannot be empty")]
    EmptySourceRef,
}

impl MemoryItem {
    pub fn new(
        agent_did: AgentDid,
        kind: MemoryKind,
        content: String,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, MemoryItemError> {
        let item = Self {
            memory_id: MemoryId::new(),
            agent_did,
            kind,
            content,
            provenance,
            source_ref,
            created_at: now,
            updated_at: now,
        };
        item.validate()?;
        Ok(item)
    }

    pub fn validate(&self) -> Result<(), MemoryItemError> {
        if self.content.trim().is_empty() {
            return Err(MemoryItemError::EmptyContent);
        }
        if self
            .source_ref
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(MemoryItemError::EmptySourceRef);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub text: String,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryQueryError {
    #[error("memory query cannot be empty")]
    EmptyText,
    #[error("memory query limit must be between 1 and {MAX_MEMORY_QUERY_LIMIT}")]
    InvalidLimit,
}

impl MemoryQuery {
    pub fn new(text: String, limit: usize) -> Result<Self, MemoryQueryError> {
        let query = Self { text, limit };
        query.validate()?;
        Ok(query)
    }

    pub fn validate(&self) -> Result<(), MemoryQueryError> {
        if self.text.trim().is_empty() {
            return Err(MemoryQueryError::EmptyText);
        }
        if !(1..=MAX_MEMORY_QUERY_LIMIT).contains(&self.limit) {
            return Err(MemoryQueryError::InvalidLimit);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryMatch {
    pub item: MemoryItem,
    pub relevance: f64,
}

#[derive(Debug, Error)]
pub enum MemoryStoreError {
    #[error(transparent)]
    InvalidItem(#[from] MemoryItemError),
    #[error(transparent)]
    InvalidQuery(#[from] MemoryQueryError),
    #[error("memory item was not found")]
    NotFound,
    #[error("memory storage is unavailable: {0}")]
    Storage(String),
}

/// 适配器必须接收调用方的 Agent DID，避免把租户隔离留给上层调用约定。
#[async_trait]
pub trait MemoryStore: Send + Sync {
    async fn upsert(&self, item: MemoryItem) -> Result<(), MemoryStoreError>;
    async fn get(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<MemoryItem, MemoryStoreError>;
    async fn search(
        &self,
        agent_did: &AgentDid,
        query: &MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, MemoryStoreError>;
    async fn delete(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<(), MemoryStoreError>;
}
