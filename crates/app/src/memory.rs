use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryItemError, MemoryKind, MemoryMatch, MemoryProvenance, MemoryQuery,
    MemoryQueryError, MemoryScopeKind, MemorySensitivity, MemoryStatus, MemoryStore,
    MemoryStoreError, MAX_MEMORY_QUERY_LIMIT,
};
use chrono::{DateTime, Utc};
use thiserror::Error;

pub const PROPOSED_MEMORY_CONFIDENCE: f64 = 0.6;

#[derive(Debug, Error)]
pub enum MemoryServiceError {
    #[error(transparent)]
    Item(#[from] MemoryItemError),
    #[error(transparent)]
    Query(#[from] MemoryQueryError),
    #[error(transparent)]
    Store(#[from] MemoryStoreError),
    #[error("memory item is not in a state that allows this transition")]
    InvalidTransition,
    #[error("memory item cannot supersede the referenced memory")]
    InvalidSupersession,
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

    /// 写入指定作用域的记忆；作用域与 scope_id 的一致性由 MemoryItem 校验。
    #[allow(clippy::too_many_arguments)]
    pub async fn capture_scoped(
        &self,
        agent_did: AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<String>,
        kind: MemoryKind,
        content: String,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        self.capture_scoped_with_sensitivity(
            agent_did,
            scope_kind,
            scope_id,
            kind,
            content,
            MemorySensitivity::Normal,
            provenance,
            source_ref,
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn capture_scoped_with_sensitivity(
        &self,
        agent_did: AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<String>,
        kind: MemoryKind,
        content: String,
        sensitivity: MemorySensitivity,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let mut item = MemoryItem::new(agent_did, kind, content, provenance, source_ref, now)?;
        item.scope_kind = scope_kind;
        item.scope_id = scope_id.map(|value| value.trim().to_owned());
        item.sensitivity = sensitivity;
        item.sanitize_secrets();
        item.validate()?;
        self.store.upsert(item.clone()).await?;
        Ok(item)
    }

    /// 模型提出的记忆先进入 candidate，必须由用户确认后才会生效。
    pub async fn propose(
        &self,
        agent_did: AgentDid,
        kind: MemoryKind,
        content: String,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        self.propose_scoped(
            agent_did,
            MemoryScopeKind::Global,
            None,
            kind,
            content,
            source_ref,
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn propose_scoped(
        &self,
        agent_did: AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<String>,
        kind: MemoryKind,
        content: String,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        self.propose_scoped_with_sensitivity(
            agent_did,
            scope_kind,
            scope_id,
            kind,
            content,
            MemorySensitivity::Normal,
            source_ref,
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn propose_scoped_with_sensitivity(
        &self,
        agent_did: AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<String>,
        kind: MemoryKind,
        content: String,
        sensitivity: MemorySensitivity,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let mut item = MemoryItem::new(
            agent_did,
            kind,
            content,
            MemoryProvenance::AgentInferred,
            source_ref,
            now,
        )?;
        item.scope_kind = scope_kind;
        item.scope_id = scope_id.map(|value| value.trim().to_owned());
        item.sensitivity = sensitivity;
        item.status = MemoryStatus::Candidate;
        item.confidence = PROPOSED_MEMORY_CONFIDENCE;
        item.sanitize_secrets();
        item.validate()?;
        self.store.upsert(item.clone()).await?;
        Ok(item)
    }

    /// 用户明确要求记住的内容可直接生效；模型调用路径由工具描述与策略约束。
    pub async fn write(
        &self,
        agent_did: AgentDid,
        kind: MemoryKind,
        content: String,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        self.write_scoped(
            agent_did,
            MemoryScopeKind::Global,
            None,
            kind,
            content,
            source_ref,
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn write_scoped(
        &self,
        agent_did: AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<String>,
        kind: MemoryKind,
        content: String,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        self.write_scoped_with_sensitivity(
            agent_did,
            scope_kind,
            scope_id,
            kind,
            content,
            MemorySensitivity::Normal,
            source_ref,
            now,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn write_scoped_with_sensitivity(
        &self,
        agent_did: AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<String>,
        kind: MemoryKind,
        content: String,
        sensitivity: MemorySensitivity,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        self.capture_scoped_with_sensitivity(
            agent_did,
            scope_kind,
            scope_id,
            kind,
            content,
            sensitivity,
            MemoryProvenance::AgentConfirmed,
            source_ref,
            now,
        )
        .await
    }

    pub async fn confirm(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let mut item = self.store.get(agent_did, memory_id).await?;
        if item.status != MemoryStatus::Candidate {
            return Err(MemoryServiceError::InvalidTransition);
        }
        item.sanitize_secrets();
        let mut superseded = None;
        if let Some(previous_id) = item.supersedes_id {
            if previous_id == item.memory_id {
                return Err(MemoryServiceError::InvalidSupersession);
            }
            let mut previous = match self.store.get(agent_did, previous_id).await {
                Ok(previous) => previous,
                Err(MemoryStoreError::NotFound) => {
                    return Err(MemoryServiceError::InvalidSupersession);
                }
                Err(error) => return Err(error.into()),
            };
            if previous.status != MemoryStatus::Superseded {
                previous.sanitize_secrets();
                previous.status = MemoryStatus::Superseded;
                previous.updated_at = now;
                previous.revision = previous.revision.saturating_add(1);
                previous.validate()?;
                superseded = Some(previous);
            }
        }
        item.status = MemoryStatus::Active;
        if matches!(item.provenance, MemoryProvenance::AgentInferred) {
            item.provenance = MemoryProvenance::AgentConfirmed;
        }
        item.updated_at = now;
        item.revision = item.revision.saturating_add(1);
        item.validate()?;
        self.store.upsert(item.clone()).await?;
        if let Some(previous) = superseded {
            self.store.upsert(previous).await?;
        }
        Ok(item)
    }

    pub async fn dismiss(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let mut item = self.store.get(agent_did, memory_id).await?;
        if item.status != MemoryStatus::Candidate {
            return Err(MemoryServiceError::InvalidTransition);
        }
        item.sanitize_secrets();
        item.status = MemoryStatus::Archived;
        item.updated_at = now;
        item.revision = item.revision.saturating_add(1);
        item.validate()?;
        self.store.upsert(item.clone()).await?;
        Ok(item)
    }

    pub async fn search(
        &self,
        agent_did: &AgentDid,
        query: MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, MemoryServiceError> {
        Ok(self
            .store
            .search(agent_did, &query)
            .await?
            .into_iter()
            .map(|mut matched| {
                matched.item.sanitize_secrets();
                matched
            })
            .collect())
    }

    pub async fn list_candidates(
        &self,
        agent_did: &AgentDid,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryServiceError> {
        validate_list_limit(limit)?;
        Ok(self
            .store
            .list(agent_did, MemoryStatus::Candidate, limit)
            .await?
            .into_iter()
            .map(redact_item)
            .collect())
    }

    pub async fn list_active(
        &self,
        agent_did: &AgentDid,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryServiceError> {
        validate_list_limit(limit)?;
        Ok(self
            .store
            .list(agent_did, MemoryStatus::Active, limit)
            .await?
            .into_iter()
            .map(redact_item)
            .collect())
    }

    pub async fn list_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<&str>,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryServiceError> {
        validate_scope(scope_kind, scope_id)?;
        validate_list_limit(limit)?;
        Ok(self
            .store
            .list_in_scope(agent_did, scope_kind, scope_id, status, limit)
            .await?
            .into_iter()
            .map(redact_item)
            .collect())
    }

    pub async fn inspect(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<MemoryItem, MemoryServiceError> {
        Ok(redact_item(self.store.get(agent_did, memory_id).await?))
    }

    pub async fn export_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryServiceError> {
        validate_optional_scope(scope_kind, scope_id)?;
        validate_list_limit(limit)?;
        let items = match scope_kind {
            None => {
                self.store
                    .list(agent_did, MemoryStatus::Active, limit)
                    .await?
            }
            Some(kind) => {
                self.store
                    .list_in_scope(agent_did, kind, scope_id, MemoryStatus::Active, limit)
                    .await?
            }
        };
        Ok(items.into_iter().map(redact_item).collect())
    }

    pub async fn forget_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<&str>,
    ) -> Result<usize, MemoryServiceError> {
        validate_optional_scope(scope_kind, scope_id)?;
        Ok(self
            .store
            .delete_scope(agent_did, scope_kind, scope_id)
            .await?)
    }

    pub async fn delete(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<(), MemoryServiceError> {
        Ok(self.store.delete(agent_did, memory_id).await?)
    }
}

fn redact_item(mut item: MemoryItem) -> MemoryItem {
    item.sanitize_secrets();
    item
}

fn validate_optional_scope(
    scope_kind: Option<MemoryScopeKind>,
    scope_id: Option<&str>,
) -> Result<(), MemoryServiceError> {
    match (scope_kind, scope_id) {
        (None, None) => Ok(()),
        (Some(kind), id) => validate_scope(kind, id),
        (None, Some(_)) => Err(MemoryItemError::InvalidScope.into()),
    }
}

fn validate_scope(
    scope_kind: MemoryScopeKind,
    scope_id: Option<&str>,
) -> Result<(), MemoryServiceError> {
    match (scope_kind, scope_id) {
        (MemoryScopeKind::Global, None) => Ok(()),
        (MemoryScopeKind::Global, Some(_)) => Err(MemoryItemError::InvalidScope.into()),
        (_, Some(id)) if !id.trim().is_empty() => Ok(()),
        _ => Err(MemoryItemError::InvalidScope.into()),
    }
}

fn validate_list_limit(limit: usize) -> Result<(), MemoryServiceError> {
    if (1..=MAX_MEMORY_QUERY_LIMIT).contains(&limit) {
        Ok(())
    } else {
        Err(MemoryQueryError::InvalidLimit.into())
    }
}
