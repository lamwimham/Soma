use agent_app::memory::MemoryServiceError;
use agent_app::memory::{MemoryDraft, MemoryRetrievalService, MemoryService};
use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryEmbedder, MemoryEmbeddingError, MemoryId, MemoryItem, MemoryKind, MemoryMatch,
    MemoryProvenance, MemoryQuery, MemoryScopeKind, MemorySensitivity, MemoryStatus, MemoryStore,
    MemoryStoreError, MAX_MEMORY_QUERY_LIMIT,
};
use async_trait::async_trait;
use chrono::TimeDelta;
use chrono::Utc;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Default)]
struct FakeStore {
    items: Mutex<Vec<MemoryItem>>,
    calls: Mutex<Vec<AgentDid>>,
    embeddings: Mutex<Vec<(AgentDid, MemoryId, String, Vec<f32>)>>,
}

#[async_trait]
impl MemoryStore for FakeStore {
    async fn upsert(&self, item: MemoryItem) -> Result<(), MemoryStoreError> {
        let mut items = self.items.lock().unwrap();
        items.retain(|entry| {
            !(entry.agent_did == item.agent_did && entry.memory_id == item.memory_id)
        });
        items.push(item);
        Ok(())
    }

    async fn get(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<MemoryItem, MemoryStoreError> {
        self.calls.lock().unwrap().push(agent_did.clone());
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|item| &item.agent_did == agent_did && item.memory_id == memory_id)
            .cloned()
            .ok_or(MemoryStoreError::NotFound)
    }

    async fn search(
        &self,
        agent_did: &AgentDid,
        query: &MemoryQuery,
    ) -> Result<Vec<MemoryMatch>, MemoryStoreError> {
        self.calls.lock().unwrap().push(agent_did.clone());
        Ok(self
            .items
            .lock()
            .unwrap()
            .iter()
            .filter(|item| {
                let scope_matches = match query.scope_kind {
                    None => true,
                    Some(kind) => {
                        item.scope_kind == kind
                            && item.scope_id.as_deref() == query.scope_id.as_deref()
                    }
                };
                &item.agent_did == agent_did
                    && item.status == query.status.unwrap_or(MemoryStatus::Active)
                    && query.kind.is_none_or(|kind| item.kind == kind)
                    && item.content.contains(&query.text)
                    && scope_matches
            })
            .take(query.limit)
            .cloned()
            .map(|item| MemoryMatch {
                item,
                relevance: 1.0,
            })
            .collect())
    }

    async fn list(
        &self,
        agent_did: &AgentDid,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryStoreError> {
        self.calls.lock().unwrap().push(agent_did.clone());
        Ok(self
            .items
            .lock()
            .unwrap()
            .iter()
            .filter(|item| &item.agent_did == agent_did && item.status == status)
            .rev()
            .take(limit)
            .cloned()
            .collect())
    }

    async fn list_in_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: MemoryScopeKind,
        scope_id: Option<&str>,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, MemoryStoreError> {
        self.calls.lock().unwrap().push(agent_did.clone());
        Ok(self
            .items
            .lock()
            .unwrap()
            .iter()
            .filter(|item| {
                &item.agent_did == agent_did
                    && item.scope_kind == scope_kind
                    && item.scope_id.as_deref() == scope_id
                    && item.status == status
            })
            .rev()
            .take(limit)
            .cloned()
            .collect())
    }

    async fn delete_scope(
        &self,
        agent_did: &AgentDid,
        scope_kind: Option<MemoryScopeKind>,
        scope_id: Option<&str>,
    ) -> Result<usize, MemoryStoreError> {
        self.calls.lock().unwrap().push(agent_did.clone());
        let mut items = self.items.lock().unwrap();
        let before = items.len();
        items.retain(|item| {
            let matches = &item.agent_did == agent_did
                && scope_kind.is_none_or(|kind| item.scope_kind == kind)
                && scope_kind.is_none_or(|_| item.scope_id.as_deref() == scope_id);
            !matches
        });
        Ok(before - items.len())
    }

    async fn load_memory_embedding(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        model: &str,
    ) -> Result<Option<Vec<f32>>, MemoryStoreError> {
        Ok(self
            .embeddings
            .lock()
            .unwrap()
            .iter()
            .find(|(agent, id, stored_model, _)| {
                agent == agent_did && *id == memory_id && stored_model == model
            })
            .map(|(_, _, _, vector)| vector.clone()))
    }

    async fn save_memory_embedding(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
        model: &str,
        vector: &[f32],
        _now: chrono::DateTime<Utc>,
    ) -> Result<(), MemoryStoreError> {
        let mut embeddings = self.embeddings.lock().unwrap();
        embeddings.retain(|(agent, id, stored_model, _)| {
            !(agent == agent_did && *id == memory_id && stored_model == model)
        });
        embeddings.push((
            agent_did.clone(),
            memory_id,
            model.to_owned(),
            vector.to_vec(),
        ));
        Ok(())
    }

    async fn delete(
        &self,
        agent_did: &AgentDid,
        memory_id: MemoryId,
    ) -> Result<(), MemoryStoreError> {
        self.calls.lock().unwrap().push(agent_did.clone());
        let mut items = self.items.lock().unwrap();
        let before = items.len();
        items.retain(|item| !(&item.agent_did == agent_did && item.memory_id == memory_id));
        if items.len() == before {
            return Err(MemoryStoreError::NotFound);
        }
        Ok(())
    }
}

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

#[tokio::test]
async fn service_scopes_capture_search_inspect_and_delete_to_agent_did() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let other = did("did:web:other.example");
    let item = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Fact,
                "Lives in Shanghai".to_owned(),
                MemoryProvenance::UserAuthored,
                Utc::now(),
            )
            .with_source_ref(Some("conversation:1".to_owned())),
        )
        .await
        .unwrap();

    let matches = service
        .search(&owner, MemoryQuery::new("Shanghai".to_owned(), 10).unwrap())
        .await
        .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(
        service
            .search(&other, MemoryQuery::new("Shanghai".to_owned(), 10).unwrap())
            .await
            .unwrap(),
        Vec::<MemoryMatch>::new()
    );
    assert!(service.inspect(&other, item.memory_id).await.is_err());
    assert!(service.delete(&other, item.memory_id).await.is_err());
    service.delete(&owner, item.memory_id).await.unwrap();
    assert!(service.inspect(&owner, item.memory_id).await.is_err());
}

#[tokio::test]
async fn proposes_confirms_supersedes_and_dismisses_with_agent_scope() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let other = did("did:web:other.example");
    let now = Utc::now();

    let candidate = service
        .propose(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers window seats".to_owned(),
                MemoryProvenance::AgentInferred,
                now,
            )
            .with_source_ref(Some("conversation:1".to_owned())),
        )
        .await
        .unwrap();
    assert_eq!(candidate.status, MemoryStatus::Candidate);
    assert_eq!(candidate.provenance, MemoryProvenance::AgentInferred);
    assert_eq!(
        service
            .search(&owner, MemoryQuery::new("window".to_owned(), 10).unwrap())
            .await
            .unwrap(),
        Vec::<MemoryMatch>::new()
    );
    assert!(matches!(
        service.confirm(&other, candidate.memory_id, now).await,
        Err(MemoryServiceError::Store(MemoryStoreError::NotFound))
    ));
    let confirmed = service
        .confirm(&owner, candidate.memory_id, now + TimeDelta::seconds(1))
        .await
        .unwrap();
    assert_eq!(confirmed.status, MemoryStatus::Active);
    assert_eq!(confirmed.provenance, MemoryProvenance::AgentConfirmed);
    assert_eq!(confirmed.revision, 1);
    assert!(matches!(
        service.confirm(&owner, candidate.memory_id, now).await,
        Err(MemoryServiceError::InvalidTransition)
    ));

    let mut replacement = service
        .propose(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers aisle seats".to_owned(),
                MemoryProvenance::AgentInferred,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    replacement.supersedes_id = Some(candidate.memory_id);
    store.upsert(replacement.clone()).await.unwrap();
    service
        .confirm(&owner, replacement.memory_id, now + TimeDelta::seconds(2))
        .await
        .unwrap();
    assert_eq!(
        service
            .inspect(&owner, candidate.memory_id)
            .await
            .unwrap()
            .status,
        MemoryStatus::Superseded
    );

    let dismissed = service
        .propose(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Note,
                "Temporary thought".to_owned(),
                MemoryProvenance::AgentInferred,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert_eq!(
        service
            .dismiss(&owner, dismissed.memory_id, now)
            .await
            .unwrap()
            .status,
        MemoryStatus::Archived
    );
    assert!(matches!(
        service.dismiss(&owner, dismissed.memory_id, now).await,
        Err(MemoryServiceError::InvalidTransition)
    ));
    assert!(matches!(
        service
            .list_candidates(&owner, MAX_MEMORY_QUERY_LIMIT + 1)
            .await,
        Err(MemoryServiceError::Query(
            agent_core::memory::MemoryQueryError::InvalidLimit
        ))
    ));
}

#[tokio::test]
async fn scoped_capture_and_list_require_matching_scope_and_return_only_matching_entries() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let other = did("did:web:other.example");
    let now = Utc::now();
    let trip_memory = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Constraint,
                "Needs vegetarian meals".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_scope(MemoryScopeKind::Trip, Some("trip-1".to_owned()))
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let proposed = service
        .propose(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Note,
                "Trip candidate".to_owned(),
                MemoryProvenance::AgentInferred,
                now,
            )
            .with_scope(MemoryScopeKind::Trip, Some("trip-1".to_owned()))
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert_eq!(proposed.status, MemoryStatus::Candidate);
    assert_eq!(proposed.scope_kind, MemoryScopeKind::Trip);
    let written = service
        .write(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Note,
                "Trip active note".to_owned(),
                MemoryProvenance::AgentConfirmed,
                now,
            )
            .with_scope(MemoryScopeKind::Trip, Some("trip-1".to_owned()))
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert_eq!(written.status, MemoryStatus::Active);
    assert_eq!(written.scope_kind, MemoryScopeKind::Trip);
    store.delete(&owner, written.memory_id).await.unwrap();
    store.delete(&owner, proposed.memory_id).await.unwrap();
    let global = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers tea".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert_eq!(
        service
            .list_scope(
                &owner,
                MemoryScopeKind::Trip,
                Some("trip-1"),
                MemoryStatus::Active,
                10
            )
            .await
            .unwrap(),
        vec![trip_memory.clone()]
    );
    assert_eq!(
        service
            .list_scope(
                &owner,
                MemoryScopeKind::Global,
                None,
                MemoryStatus::Active,
                10
            )
            .await
            .unwrap(),
        vec![global]
    );
    assert!(service
        .list_scope(
            &other,
            MemoryScopeKind::Trip,
            Some("trip-1"),
            MemoryStatus::Active,
            10
        )
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        service
            .list_scope(
                &owner,
                MemoryScopeKind::Trip,
                None,
                MemoryStatus::Active,
                10
            )
            .await,
        Err(MemoryServiceError::Item(
            agent_core::memory::MemoryItemError::InvalidScope
        ))
    ));
    assert!(matches!(
        service
            .capture(
                MemoryDraft::new(
                    owner.clone(),
                    MemoryKind::Note,
                    "Invalid scope".to_owned(),
                    MemoryProvenance::UserAuthored,
                    now
                )
                .with_scope(MemoryScopeKind::Global, Some("trip-1".to_owned()))
                .with_source_ref(None)
            )
            .await,
        Err(MemoryServiceError::Item(
            agent_core::memory::MemoryItemError::InvalidScope
        ))
    ));
}

#[tokio::test]
async fn redacts_secrets_and_exports_or_forgets_memory_by_scope() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let other = did("did:web:other.example");
    let now = Utc::now();
    let sensitive = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Note,
                "api_key=sk-123456 password=hunter2 keep green tea".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_scope(MemoryScopeKind::Trip, Some("trip-1".to_owned()))
            .with_sensitivity(MemorySensitivity::Sensitive)
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert!(sensitive.redacted);
    assert_eq!(sensitive.sensitivity, MemorySensitivity::Sensitive);
    assert!(!sensitive.content.contains("sk-123456"));
    assert!(!sensitive.content.contains("hunter2"));
    assert!(sensitive.content.contains("keep green tea"));

    let global = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Fact,
                "Global note".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let other_item = service
        .capture(
            MemoryDraft::new(
                other.clone(),
                MemoryKind::Fact,
                "Other agent note".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();

    // 旧数据直接写入存储的明文在读取路径也会被脱敏。
    let mut legacy = MemoryItem::new(
        owner.clone(),
        MemoryKind::Note,
        "token=plain-secret legacy".to_owned(),
        MemoryProvenance::Imported,
        None,
        now,
    )
    .unwrap();
    legacy.memory_id = MemoryId::from(Uuid::from_u128(77));
    let legacy_id = legacy.memory_id;
    store.upsert(legacy).await.unwrap();
    let inspected = service.inspect(&owner, legacy_id).await.unwrap();
    assert!(!inspected.content.contains("plain-secret"));
    assert!(inspected.redacted);

    let exported = service.export_scope(&owner, None, None, 10).await.unwrap();
    assert_eq!(exported.len(), 3);
    assert!(exported
        .iter()
        .all(|item| !item.content.contains("hunter2") && !item.content.contains("sk-123456")));
    let trip_export = service
        .export_scope(&owner, Some(MemoryScopeKind::Trip), Some("trip-1"), 10)
        .await
        .unwrap();
    assert_eq!(trip_export, vec![sensitive.clone()]);
    assert!(matches!(
        service
            .export_scope(&owner, Some(MemoryScopeKind::Trip), None, 10)
            .await,
        Err(MemoryServiceError::Item(
            agent_core::memory::MemoryItemError::InvalidScope
        ))
    ));

    // secret_ref 只允许携带显式 source_ref 的不透明引用。
    assert!(matches!(
        service
            .capture(
                MemoryDraft::new(
                    owner.clone(),
                    MemoryKind::Note,
                    "Vault pointer".to_owned(),
                    MemoryProvenance::Imported,
                    now
                )
                .with_scope(MemoryScopeKind::Global, None)
                .with_sensitivity(MemorySensitivity::SecretRef)
                .with_source_ref(None)
            )
            .await,
        Err(MemoryServiceError::Item(
            agent_core::memory::MemoryItemError::SecretRefRequiresSource
        ))
    ));
    let secret_ref = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Note,
                "Vault pointer".to_owned(),
                MemoryProvenance::Imported,
                now,
            )
            .with_scope(MemoryScopeKind::Global, None)
            .with_sensitivity(MemorySensitivity::SecretRef)
            .with_source_ref(Some("vault:travel/passport".to_owned())),
        )
        .await
        .unwrap();
    assert_eq!(secret_ref.sensitivity, MemorySensitivity::SecretRef);

    let removed = service
        .forget_scope(&owner, Some(MemoryScopeKind::Trip), Some("trip-1"))
        .await
        .unwrap();
    assert_eq!(removed, 1);
    assert!(service.inspect(&owner, sensitive.memory_id).await.is_err());
    assert!(service.inspect(&owner, global.memory_id).await.is_ok());
    let removed = service.forget_scope(&owner, None, None).await.unwrap();
    assert_eq!(removed, 3);
    assert!(service
        .export_scope(&owner, None, None, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(service.inspect(&other, other_item.memory_id).await.is_ok());
    assert!(matches!(
        service.forget_scope(&owner, None, Some("trip-1")).await,
        Err(MemoryServiceError::Item(
            agent_core::memory::MemoryItemError::InvalidScope
        ))
    ));
}

#[derive(Debug)]
struct MockEmbedder;

#[async_trait]
impl MemoryEmbedder for MockEmbedder {
    fn model_id(&self) -> &str {
        "mock"
    }

    async fn embed(&self, text: &str) -> Result<Vec<f32>, MemoryEmbeddingError> {
        let lower = text.to_ascii_lowercase();
        if lower.contains("plane") || lower.contains("flight") {
            Ok(vec![1.0, 0.0])
        } else if lower.contains("tea") {
            Ok(vec![0.0, 1.0])
        } else {
            Ok(vec![0.5, 0.5])
        }
    }
}

#[derive(Debug)]
struct BrokenEmbedder;

#[async_trait]
impl MemoryEmbedder for BrokenEmbedder {
    fn model_id(&self) -> &str {
        "broken"
    }

    async fn embed(&self, _text: &str) -> Result<Vec<f32>, MemoryEmbeddingError> {
        Err(MemoryEmbeddingError::Unavailable)
    }
}

#[tokio::test]
async fn hybrid_retrieval_falls_back_and_memory_get_records_usage_without_rewriting_entry() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let other = did("did:web:other.example");
    let now = Utc::now();
    let flight = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers flights with aisle seats".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let tea = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers green tea".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let candidate = service
        .propose(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers flights maybe".to_owned(),
                MemoryProvenance::AgentInferred,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let mut expired = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers flights last year".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    expired.valid_to = Some(now - TimeDelta::seconds(1));
    store.upsert(expired).await.unwrap();

    let query = MemoryQuery::new("plane".to_owned(), 5).unwrap().at(now);
    assert!(MemoryRetrievalService::with_embedder(store.as_ref(), None)
        .search(&owner, query.clone())
        .await
        .unwrap()
        .is_empty());
    assert!(
        MemoryRetrievalService::with_embedder(store.as_ref(), Some(&BrokenEmbedder))
            .search(&owner, query.clone())
            .await
            .unwrap()
            .is_empty()
    );
    let hybrid = MemoryRetrievalService::with_embedder(store.as_ref(), Some(&MockEmbedder))
        .search(&owner, query.clone())
        .await
        .unwrap();
    assert_eq!(hybrid[0].item.memory_id, flight.memory_id);
    assert!(hybrid.iter().any(|hit| hit.item.memory_id == tea.memory_id));
    assert!(!hybrid
        .iter()
        .any(|hit| hit.item.memory_id == candidate.memory_id
            || hit.item.status != MemoryStatus::Active));
    let lexical_with_kind = service
        .search(&owner, query.clone().with_kind(MemoryKind::Fact))
        .await
        .unwrap();
    assert!(lexical_with_kind.is_empty());
    let candidate_hits = service
        .search(
            &owner,
            MemoryQuery::new("flights".to_owned(), 5)
                .unwrap()
                .at(now)
                .with_status(MemoryStatus::Candidate)
                .with_kind(MemoryKind::Preference),
        )
        .await
        .unwrap();
    assert_eq!(candidate_hits.len(), 1);
    assert_eq!(candidate_hits[0].item.memory_id, candidate.memory_id);

    let revision = flight.revision;
    let updated_at = flight.updated_at;
    let first_get = service
        .get_active(&owner, flight.memory_id, now + TimeDelta::seconds(1))
        .await
        .unwrap();
    assert_eq!(first_get.use_count, 1);
    assert_eq!(first_get.last_used_at, Some(now + TimeDelta::seconds(1)));
    assert_eq!(first_get.revision, revision);
    assert_eq!(first_get.updated_at, updated_at);
    let second_get = service
        .get_active(&owner, flight.memory_id, now + TimeDelta::seconds(2))
        .await
        .unwrap();
    assert_eq!(second_get.use_count, 2);
    assert_eq!(second_get.last_used_at, Some(now + TimeDelta::seconds(2)));
    assert!(matches!(
        service.get_active(&owner, candidate.memory_id, now).await,
        Err(MemoryServiceError::Store(MemoryStoreError::NotFound))
    ));
    assert!(matches!(
        service.get_active(&other, flight.memory_id, now).await,
        Err(MemoryServiceError::Store(MemoryStoreError::NotFound))
    ));
}

#[derive(Debug)]
struct FailingExtractor;

#[async_trait]
impl agent_app::memory::MemoryExtractor for FailingExtractor {
    async fn extract(
        &self,
        _checkpoint_id: Uuid,
        _summary: &str,
        _now: chrono::DateTime<Utc>,
    ) -> Result<Vec<agent_app::memory::ExtractedCandidate>, agent_app::memory::MemoryExtractionError>
    {
        Err(agent_app::memory::MemoryExtractionError::Unavailable)
    }
}

#[tokio::test]
async fn extracts_bounded_idempotent_candidates_and_proposes_supersession() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let now = Utc::now();
    let checkpoint = Uuid::now_v7();
    let summary = "## Objective\n- The user prefers window seats.\n- The user is allergic to peanuts.\n- Last trip: buy JR pass early.\n- The user lives in Kyoto.\n- Weather was sunny.\n- The user likes tea password=hunter2.";

    let report = service
        .extract_candidates_from_summary(&owner, checkpoint, summary, now, 5, None)
        .await
        .unwrap();
    assert_eq!(report.created, 5);
    assert_eq!(report.supersessions, 0);
    let candidates = service.list_candidates(&owner, 10).await.unwrap();
    assert_eq!(candidates.len(), 1);
    let fact = candidates
        .iter()
        .find(|item| item.content == "lives in Kyoto")
        .expect("fact extracted");
    assert_eq!(fact.kind, MemoryKind::Fact);
    assert_eq!(fact.status, MemoryStatus::Candidate);
    assert_eq!(fact.provenance, MemoryProvenance::AgentInferred);
    assert_eq!(
        fact.source_ref.as_deref(),
        Some(format!("compaction:{checkpoint}").as_str())
    );
    let active = service.list_active(&owner, 10).await.unwrap();
    assert_eq!(active.len(), 4);
    let preference = active
        .iter()
        .find(|item| item.content == "prefers window seats")
        .expect("preference extracted");
    assert_eq!(preference.kind, MemoryKind::Preference);
    assert_eq!(preference.confidence, 0.55);
    let constraint = active
        .iter()
        .find(|item| item.kind == MemoryKind::Constraint)
        .expect("constraint extracted");
    assert!(constraint.content.contains("allergic to peanuts"));
    let tea = active
        .iter()
        .find(|item| item.content.contains("likes tea"))
        .unwrap();
    assert!(tea.redacted);
    assert!(!tea.content.contains("hunter2"));
    assert!(active
        .iter()
        .any(|item| item.kind == MemoryKind::PastTripInsight));

    // 重复运行幂等；不重复生成候选。
    let repeat = service
        .extract_candidates_from_summary(&owner, checkpoint, summary, now, 5, None)
        .await
        .unwrap();
    assert_eq!(repeat.created, 0);
    assert_eq!(repeat.duplicates, 5);

    // 外部抽取器失败时 fail-open 回退到确定性抽取。
    let fallback = service
        .extract_candidates_from_summary(
            &owner,
            Uuid::now_v7(),
            "The user prefers trains.",
            now,
            5,
            Some(&FailingExtractor),
        )
        .await
        .unwrap();
    assert_eq!(fallback.created, 1);

    // 与现有 active 内容高度相似时生成 supersession 候选，不自动覆盖。
    let other_store = Arc::new(FakeStore::default());
    let service = MemoryService::new(other_store.as_ref());
    let existing = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers window seats on flights".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(Some("user:1".to_owned())),
        )
        .await
        .unwrap();
    let report = service
        .extract_candidates_from_summary(
            &owner,
            Uuid::now_v7(),
            "The user prefers aisle seats on flights.",
            now,
            3,
            None,
        )
        .await
        .unwrap();
    assert_eq!(report.created, 1);
    assert_eq!(report.supersessions, 1);
    assert!(service
        .list_candidates(&owner, 10)
        .await
        .unwrap()
        .is_empty());
    let replacement = service
        .list_active(&owner, 10)
        .await
        .unwrap()
        .into_iter()
        .find(|item| item.content == "prefers aisle seats on flights")
        .expect("replacement activated");
    assert_eq!(replacement.supersedes_id, Some(existing.memory_id));
    assert_eq!(
        service
            .inspect(&owner, existing.memory_id)
            .await
            .unwrap()
            .status,
        MemoryStatus::Superseded
    );

    // 候选数量受 max_candidates 限制。
    let capped_store = Arc::new(FakeStore::default());
    let capped = MemoryService::new(capped_store.as_ref());
    let report = capped
        .extract_candidates_from_summary(
            &owner,
            Uuid::now_v7(),
            "The user prefers tea.\nThe user likes trains.\nLast trip: buy JR pass early.",
            now,
            1,
            None,
        )
        .await
        .unwrap();
    assert_eq!(report.created, 1);
    assert_eq!(capped.list_active(&owner, 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn consolidation_archives_expired_duplicates_and_decays_stale_confidence_idempotently() {
    let store = Arc::new(FakeStore::default());
    let service = MemoryService::new(store.as_ref());
    let owner = did("did:web:owner.example");
    let now = Utc::now();
    let mut kept = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers tea".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    kept.pinned = true;
    kept.confidence = 0.9;
    store.upsert(kept.clone()).await.unwrap();
    let duplicate = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers tea!".to_owned(),
                MemoryProvenance::AgentConfirmed,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let mut expired = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Constraint,
                "Old visa rule".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    expired.valid_to = Some(now - TimeDelta::days(1));
    store.upsert(expired.clone()).await.unwrap();
    let mut stale = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Fact,
                "Stale fact".to_owned(),
                MemoryProvenance::UserAuthored,
                now,
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    stale.updated_at = now - TimeDelta::days(120);
    stale.confidence = 1.0;
    store.upsert(stale.clone()).await.unwrap();

    let report = service.consolidate(&owner, now, 100).await.unwrap();
    assert_eq!(report.archived_expired, 1);
    assert_eq!(report.archived_duplicates, 1);
    assert_eq!(report.decayed, 1);
    assert_eq!(
        service
            .inspect(&owner, kept.memory_id)
            .await
            .unwrap()
            .status,
        MemoryStatus::Active
    );
    assert_eq!(
        service
            .inspect(&owner, duplicate.memory_id)
            .await
            .unwrap()
            .status,
        MemoryStatus::Archived
    );
    assert_eq!(
        service
            .inspect(&owner, expired.memory_id)
            .await
            .unwrap()
            .status,
        MemoryStatus::Archived
    );
    assert_eq!(
        service
            .inspect(&owner, stale.memory_id)
            .await
            .unwrap()
            .confidence,
        0.7
    );
    let again = service.consolidate(&owner, now, 100).await.unwrap();
    assert_eq!(again.archived_expired, 0);
    assert_eq!(again.archived_duplicates, 0);
    assert_eq!(again.decayed, 0);
}
