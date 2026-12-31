use agent_core::identity::AgentDid;
use std::collections::HashMap;

use agent_core::memory::{
    MemoryEmbedder, MemoryId, MemoryItem, MemoryItemError, MemoryKind, MemoryMatch,
    MemoryProvenance, MemoryQuery, MemoryQueryError, MemoryScopeKind, MemorySensitivity,
    MemoryStatus, MemoryStore, MemoryStoreError, MAX_MEMORY_QUERY_LIMIT,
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

    /// 精确读取一条 active 记忆并记录使用反馈；不改变 revision/updated_at。
    pub async fn get_active(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let mut item = self.store.get(agent_did, memory_id).await?;
        if item.status != MemoryStatus::Active || !item.is_valid_at(now) {
            return Err(MemoryStoreError::NotFound.into());
        }
        item.sanitize_secrets();
        item.last_used_at = Some(now);
        item.use_count = item.use_count.saturating_add(1);
        item.validate()?;
        self.store.upsert(item.clone()).await?;
        Ok(item)
    }

    /// 可选 embedding 的混合检索；embedder 缺失或失败时与纯关键词检索保持一致。
    pub async fn search_with_embedder(
        &self,
        agent_did: &AgentDid,
        query: MemoryQuery,
        embedder: Option<&dyn MemoryEmbedder>,
    ) -> Result<Vec<MemoryMatch>, MemoryServiceError> {
        let lexical = self.search(agent_did, query.clone()).await?;
        let Some(embedder) = embedder else {
            return Ok(lexical);
        };
        let Ok(query_vector) = embedder.embed(&query.text).await else {
            return Ok(lexical);
        };
        if query_vector.is_empty() || query_vector.iter().any(|value| !value.is_finite()) {
            return Ok(lexical);
        }
        let status = query.status.unwrap_or(MemoryStatus::Active);
        let mut candidates = match query.scope_kind {
            None => {
                self.store
                    .list(agent_did, status, MAX_MEMORY_QUERY_LIMIT)
                    .await?
            }
            Some(kind) => {
                self.store
                    .list_in_scope(
                        agent_did,
                        kind,
                        query.scope_id.as_deref(),
                        status,
                        MAX_MEMORY_QUERY_LIMIT,
                    )
                    .await?
            }
        };
        candidates.retain(|item| {
            query.kind.is_none_or(|kind| item.kind == kind)
                && query.as_of.is_none_or(|now| item.is_valid_at(now))
        });

        let mut entries: HashMap<MemoryId, (MemoryItem, f64, Option<f64>)> = HashMap::new();
        for item in candidates {
            entries.insert(item.memory_id, (item, 0.0, None));
        }
        for matched in &lexical {
            let entry = entries
                .entry(matched.item.memory_id)
                .or_insert_with(|| (matched.item.clone(), 0.0, None));
            entry.1 = 1.0;
        }
        let mut semantic_any = false;
        let model = embedder.model_id();
        for (item, _, semantic) in entries.values_mut() {
            let vector = match self
                .store
                .load_memory_embedding(agent_did, item.memory_id, model)
                .await
            {
                Ok(Some(vector)) => Some(vector),
                _ => match embedder.embed(&item.content).await {
                    Ok(vector) if !vector.is_empty() => {
                        let _ = self
                            .store
                            .save_memory_embedding(
                                agent_did,
                                item.memory_id,
                                model,
                                &vector,
                                query.as_of.unwrap_or(item.updated_at),
                            )
                            .await;
                        Some(vector)
                    }
                    _ => None,
                },
            };
            if let Some(vector) = vector {
                if let Some(score) = cosine_similarity(&query_vector, &vector) {
                    *semantic = Some(score);
                    semantic_any = true;
                }
            }
        }
        if !semantic_any {
            return Ok(lexical);
        }
        let mut ranked = entries
            .into_values()
            .map(|(mut item, lexical, semantic)| {
                item.sanitize_secrets();
                let relevance = hybrid_score(&item, lexical, semantic.unwrap_or(0.0), query.as_of);
                MemoryMatch { item, relevance }
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            right
                .relevance
                .total_cmp(&left.relevance)
                .then_with(|| right.item.updated_at.cmp(&left.item.updated_at))
                .then_with(|| {
                    let left: uuid::Uuid = left.item.memory_id.into();
                    let right: uuid::Uuid = right.item.memory_id.into();
                    left.cmp(&right)
                })
        });
        ranked.truncate(query.limit);
        Ok(ranked)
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

fn cosine_similarity(left: &[f32], right: &[f32]) -> Option<f64> {
    if left.len() != right.len() || left.is_empty() {
        return None;
    }
    let mut dot = 0.0f64;
    let mut left_norm = 0.0f64;
    let mut right_norm = 0.0f64;
    for (a, b) in left.iter().zip(right) {
        let a = f64::from(*a);
        let b = f64::from(*b);
        dot += a * b;
        left_norm += a * a;
        right_norm += b * b;
    }
    if left_norm == 0.0 || right_norm == 0.0 {
        return Some(0.0);
    }
    Some(dot / (left_norm.sqrt() * right_norm.sqrt()))
}

fn hybrid_score(
    item: &MemoryItem,
    lexical: f64,
    semantic: f64,
    as_of: Option<DateTime<Utc>>,
) -> f64 {
    let semantic = semantic.clamp(0.0, 1.0);
    let recency = as_of.map_or(1.0, |now| {
        let age_days = (now - item.updated_at).num_seconds().max(0) as f64 / 86_400.0;
        1.0 / (1.0 + age_days / 30.0)
    });
    let pinned = if item.pinned { 0.05 } else { 0.0 };
    (0.55 * lexical + 0.30 * semantic + 0.05 * item.confidence + 0.05 * recency + pinned)
        .clamp(0.0, 1.0)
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
