use agent_core::identity::AgentDid;
use std::collections::HashMap;

use agent_core::memory::{
    MemoryEmbedder, MemoryId, MemoryItem, MemoryItemError, MemoryKind, MemoryMatch,
    MemoryProvenance, MemoryQuery, MemoryQueryError, MemoryScopeKind, MemorySensitivity,
    MemoryStatus, MemoryStore, MemoryStoreError, MAX_MEMORY_QUERY_LIMIT,
};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use thiserror::Error;
use uuid::Uuid;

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

#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedCandidate {
    pub kind: MemoryKind,
    pub content: String,
    pub confidence: f64,
    pub valid_from: Option<DateTime<Utc>>,
    pub valid_to: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtractionReport {
    pub created: usize,
    pub duplicates: usize,
    pub supersessions: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConsolidationReport {
    pub scanned: usize,
    pub archived_expired: usize,
    pub archived_duplicates: usize,
    pub decayed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryExtractionError {
    #[error("memory extraction is unavailable")]
    Unavailable,
    #[error("memory extraction input is invalid")]
    InvalidInput,
}

/// 可选的外部抽取端口；未提供或失败时使用确定性离线抽取。
#[async_trait::async_trait]
pub trait MemoryExtractor: Send + Sync + std::fmt::Debug {
    async fn extract(
        &self,
        checkpoint_id: Uuid,
        summary: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<ExtractedCandidate>, MemoryExtractionError>;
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

    /// Store a low-risk inferred memory as active. The caller must apply the
    /// automatic-memory policy before using this path.
    #[allow(clippy::too_many_arguments)]
    pub async fn capture_inferred_scoped_with_sensitivity(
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
            MemoryProvenance::AgentInferred,
            source_ref,
            now,
        )
        .await
    }

    /// Automatic memory is limited to durable, low-risk preference-like facts.
    pub fn should_auto_activate(kind: MemoryKind, sensitivity: MemorySensitivity) -> bool {
        sensitivity == MemorySensitivity::Normal
            && matches!(
                kind,
                MemoryKind::Preference | MemoryKind::Constraint | MemoryKind::PastTripInsight
            )
    }

    /// 模型提出的记忆按自动记忆策略决定是否立即生效。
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

    /// Update an active or review memory while preserving its identity and scope.
    pub async fn update(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        content: String,
        sensitivity: MemorySensitivity,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, MemoryServiceError> {
        let mut item = self.store.get(agent_did, memory_id).await?;
        if !matches!(item.status, MemoryStatus::Active | MemoryStatus::Candidate) {
            return Err(MemoryServiceError::InvalidTransition);
        }
        item.content = content.trim().to_owned();
        item.sensitivity = sensitivity;
        item.updated_at = now;
        item.revision = item.revision.saturating_add(1);
        item.sanitize_secrets();
        item.validate()?;
        self.store.upsert(item.clone()).await?;
        Ok(redact_item(item))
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

    /// 从 compaction 摘要抽取有界记忆；低风险条目自动激活，其余保留待处理。
    #[allow(clippy::too_many_arguments)]
    pub async fn extract_candidates_from_summary(
        &self,
        agent_did: &AgentDid,
        checkpoint_id: Uuid,
        summary: &str,
        now: DateTime<Utc>,
        max_candidates: usize,
        extractor: Option<&dyn MemoryExtractor>,
    ) -> Result<ExtractionReport, MemoryServiceError> {
        let max_candidates = max_candidates.clamp(1, 10);
        let summary = summary.trim();
        if summary.is_empty() {
            return Ok(empty_extraction_report());
        }
        let drafts = match extractor {
            Some(extractor) => match extractor.extract(checkpoint_id, summary, now).await {
                Ok(drafts) if !drafts.is_empty() => drafts,
                _ => deterministic_extract(summary, now),
            },
            None => deterministic_extract(summary, now),
        };
        let mut existing = self
            .store
            .list(agent_did, MemoryStatus::Active, MAX_MEMORY_QUERY_LIMIT)
            .await?;
        existing.extend(
            self.store
                .list(agent_did, MemoryStatus::Candidate, MAX_MEMORY_QUERY_LIMIT)
                .await?,
        );
        let source_ref = format!("compaction:{checkpoint_id}");
        let mut report = ExtractionReport::default();
        for draft in drafts.into_iter().take(max_candidates) {
            let content = draft.content.trim();
            if content.is_empty() || content.len() > 1024 {
                report.skipped = report.skipped.saturating_add(1);
                continue;
            }
            let mut item = MemoryItem::new(
                agent_did.clone(),
                draft.kind,
                content.to_owned(),
                MemoryProvenance::AgentInferred,
                Some(source_ref.clone()),
                now,
            )?;
            item.status = if Self::should_auto_activate(item.kind, item.sensitivity) {
                MemoryStatus::Active
            } else {
                MemoryStatus::Candidate
            };
            item.confidence = draft.confidence.clamp(0.0, 1.0);
            item.valid_from = draft.valid_from;
            item.valid_to = draft.valid_to;
            item.sanitize_secrets();
            item.validate()?;
            let normalized = normalize_content(&item.content);
            if existing
                .iter()
                .any(|existing| normalize_content(&existing.content) == normalized)
            {
                report.duplicates = report.duplicates.saturating_add(1);
                continue;
            }
            let superseded = best_supersession(&existing, &normalized);
            item.supersedes_id = superseded.map(|item| item.memory_id);
            item.validate()?;
            self.store.upsert(item.clone()).await?;
            if item.status == MemoryStatus::Active {
                if let Some(previous) = superseded {
                    let mut previous = previous.clone();
                    previous.status = MemoryStatus::Superseded;
                    previous.updated_at = now;
                    previous.revision = previous.revision.saturating_add(1);
                    previous.validate()?;
                    self.store.upsert(previous.clone()).await?;
                    if let Some(existing_item) = existing
                        .iter_mut()
                        .find(|existing_item| existing_item.memory_id == previous.memory_id)
                    {
                        *existing_item = previous;
                    }
                }
            }
            if item.supersedes_id.is_some() {
                report.supersessions = report.supersessions.saturating_add(1);
            }
            report.created = report.created.saturating_add(1);
            existing.push(item);
        }
        Ok(report)
    }

    /// 确定性维护：归档过期条目与重复条目，并对长期未更新的非置顶条目做单次置信度下限调整。
    pub async fn consolidate(
        &self,
        agent_did: &AgentDid,
        now: DateTime<Utc>,
        max_items: usize,
    ) -> Result<ConsolidationReport, MemoryServiceError> {
        let max_items = max_items.clamp(1, MAX_MEMORY_QUERY_LIMIT);
        let mut items = self
            .store
            .list(agent_did, MemoryStatus::Active, max_items)
            .await?;
        items.extend(
            self.store
                .list(agent_did, MemoryStatus::Candidate, max_items)
                .await?,
        );
        let mut report = ConsolidationReport::default();
        let mut upserts = 0usize;
        let mut keep = HashMap::new();
        for item in &items {
            let key = (
                item.scope_kind.as_str(),
                item.scope_id.clone(),
                normalize_content(&item.content),
            );
            keep.entry(key)
                .and_modify(|kept: &mut MemoryItem| {
                    if consolidation_rank(item) > consolidation_rank(kept) {
                        *kept = item.clone();
                    }
                })
                .or_insert_with(|| item.clone());
        }
        for mut item in items {
            if report.scanned >= max_items || upserts >= max_items {
                break;
            }
            report.scanned = report.scanned.saturating_add(1);
            let key = (
                item.scope_kind.as_str(),
                item.scope_id.clone(),
                normalize_content(&item.content),
            );
            let duplicate = keep
                .get(&key)
                .is_some_and(|kept| kept.memory_id != item.memory_id);
            let expired = item.valid_to.is_some_and(|valid_to| valid_to <= now);
            if duplicate || expired {
                item.status = MemoryStatus::Archived;
                item.updated_at = now;
                item.revision = item.revision.saturating_add(1);
                item.sanitize_secrets();
                item.validate()?;
                self.store.upsert(item.clone()).await?;
                if expired {
                    report.archived_expired = report.archived_expired.saturating_add(1);
                } else {
                    report.archived_duplicates = report.archived_duplicates.saturating_add(1);
                }
                upserts = upserts.saturating_add(1);
                continue;
            }
            if item.status == MemoryStatus::Active
                && !item.pinned
                && item.confidence > 0.7
                && item.updated_at <= now - TimeDelta::days(90)
            {
                item.confidence = 0.7;
                item.sanitize_secrets();
                item.validate()?;
                self.store.upsert(item).await?;
                report.decayed = report.decayed.saturating_add(1);
                upserts = upserts.saturating_add(1);
            }
        }
        Ok(report)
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

fn empty_extraction_report() -> ExtractionReport {
    ExtractionReport {
        created: 0,
        duplicates: 0,
        supersessions: 0,
        skipped: 0,
    }
}

fn normalize_content(content: &str) -> String {
    content
        .chars()
        .flat_map(|character| character.to_lowercase())
        .map(|character| {
            if character.is_alphanumeric() || character.is_whitespace() {
                character
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokens(content: &str) -> Vec<String> {
    normalize_content(content)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn similarity(left: &str, right: &str) -> f64 {
    let left = tokens(left);
    let right = tokens(right);
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let left_set = left.into_iter().collect::<std::collections::HashSet<_>>();
    let right_set = right.into_iter().collect::<std::collections::HashSet<_>>();
    let intersection = left_set.intersection(&right_set).count() as f64;
    let union = left_set.union(&right_set).count() as f64;
    intersection / union
}

fn best_supersession<'a>(existing: &'a [MemoryItem], candidate: &str) -> Option<&'a MemoryItem> {
    existing
        .iter()
        .filter(|item| item.status == MemoryStatus::Active)
        .filter_map(|item| {
            let score = similarity(&item.content, candidate);
            (score >= 0.6).then_some((score, item))
        })
        .max_by(|(left_score, left), (right_score, right)| {
            left_score
                .total_cmp(right_score)
                .then_with(|| left.updated_at.cmp(&right.updated_at))
                .then_with(|| {
                    let left: Uuid = left.memory_id.into();
                    let right: Uuid = right.memory_id.into();
                    left.cmp(&right)
                })
        })
        .map(|(_, item)| item)
}

fn consolidation_rank(
    item: &MemoryItem,
) -> (bool, u8, u64, std::cmp::Reverse<DateTime<Utc>>, Uuid) {
    let provenance_rank = match item.provenance {
        MemoryProvenance::UserAuthored => 3,
        MemoryProvenance::AgentConfirmed => 2,
        MemoryProvenance::Imported | MemoryProvenance::ToolObserved => 1,
        MemoryProvenance::AgentInferred => 0,
    };
    (
        item.pinned,
        provenance_rank,
        item.confidence.to_bits(),
        std::cmp::Reverse(item.created_at),
        item.memory_id.into(),
    )
}

fn deterministic_extract(summary: &str, now: DateTime<Utc>) -> Vec<ExtractedCandidate> {
    let mut drafts = Vec::new();
    for line in summary
        .split(['\n', '.', '。', ';', '；'])
        .map(|line| {
            line.trim()
                .trim_start_matches(|character: char| {
                    matches!(character, '-' | '*' | '•' | '#' | ' ' | '\t')
                        || character.is_ascii_digit()
                })
                .trim()
        })
        .filter(|line| line.len() >= 8 && line.len() <= 400)
    {
        let lower = line.to_lowercase();
        let kind = if [
            "allergic",
            "cannot",
            "can't",
            "must not",
            "needs",
            "requires",
            "constraint",
            "vegan",
            "vegetarian",
            "过敏",
            "不能",
            "需要",
            "忌口",
            "约束",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
        {
            MemoryKind::Constraint
        } else if [
            "past trip",
            "last trip",
            "previous trip",
            "learned",
            "上次",
            "之前旅行",
            "经验",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
        {
            MemoryKind::PastTripInsight
        } else if [
            "prefers",
            "likes",
            "favors",
            "loves",
            "would rather",
            "喜欢",
            "偏好",
            "想要",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
        {
            MemoryKind::Preference
        } else if [
            "lives in",
            "works as",
            "passport",
            "born in",
            "住在",
            "出生于",
            "职业是",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
        {
            MemoryKind::Fact
        } else {
            continue;
        };
        let mut content = line.to_owned();
        for prefix in ["the user ", "user ", "用户"] {
            if content.to_lowercase().starts_with(prefix) {
                content = content[prefix.len()..].trim().to_owned();
                break;
            }
        }
        if content.is_empty() {
            continue;
        }
        let valid_to = parse_validity_hint(&lower).and_then(|date| {
            let end = date.and_hms_opt(23, 59, 59)?.and_utc();
            (end > now).then_some(end)
        });
        drafts.push(ExtractedCandidate {
            kind,
            content,
            confidence: 0.55,
            valid_from: None,
            valid_to,
        });
    }
    drafts
}

fn parse_validity_hint(lower: &str) -> Option<NaiveDate> {
    let marker = ["until ", "before ", "有效期至", "截止"]
        .iter()
        .find_map(|marker| lower.find(marker).map(|index| index + marker.len()))?;
    let date = lower[marker..].split_whitespace().next()?;
    NaiveDate::parse_from_str(
        date.trim_matches(|c: char| !c.is_ascii_digit() && c != '-'),
        "%Y-%m-%d",
    )
    .ok()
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
