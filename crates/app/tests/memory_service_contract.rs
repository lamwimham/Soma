use agent_app::memory::MemoryService;
use agent_app::memory::MemoryServiceError;
use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryKind, MemoryMatch, MemoryProvenance, MemoryQuery, MemoryScopeKind,
    MemoryStatus, MemoryStore, MemoryStoreError, MAX_MEMORY_QUERY_LIMIT,
};
use async_trait::async_trait;
use chrono::TimeDelta;
use chrono::Utc;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FakeStore {
    items: Mutex<Vec<MemoryItem>>,
    calls: Mutex<Vec<AgentDid>>,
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
                    && item.status == MemoryStatus::Active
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
            owner.clone(),
            MemoryKind::Fact,
            "Lives in Shanghai".to_owned(),
            MemoryProvenance::UserAuthored,
            Some("conversation:1".to_owned()),
            Utc::now(),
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
            owner.clone(),
            MemoryKind::Preference,
            "Prefers window seats".to_owned(),
            Some("conversation:1".to_owned()),
            now,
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
            owner.clone(),
            MemoryKind::Preference,
            "Prefers aisle seats".to_owned(),
            None,
            now,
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
            owner.clone(),
            MemoryKind::Note,
            "Temporary thought".to_owned(),
            None,
            now,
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
        .capture_scoped(
            owner.clone(),
            MemoryScopeKind::Trip,
            Some("trip-1".to_owned()),
            MemoryKind::Constraint,
            "Needs vegetarian meals".to_owned(),
            MemoryProvenance::UserAuthored,
            None,
            now,
        )
        .await
        .unwrap();
    let proposed = service
        .propose_scoped(
            owner.clone(),
            MemoryScopeKind::Trip,
            Some("trip-1".to_owned()),
            MemoryKind::Note,
            "Trip candidate".to_owned(),
            None,
            now,
        )
        .await
        .unwrap();
    assert_eq!(proposed.status, MemoryStatus::Candidate);
    assert_eq!(proposed.scope_kind, MemoryScopeKind::Trip);
    let written = service
        .write_scoped(
            owner.clone(),
            MemoryScopeKind::Trip,
            Some("trip-1".to_owned()),
            MemoryKind::Note,
            "Trip active note".to_owned(),
            None,
            now,
        )
        .await
        .unwrap();
    assert_eq!(written.status, MemoryStatus::Active);
    assert_eq!(written.scope_kind, MemoryScopeKind::Trip);
    store.delete(&owner, written.memory_id).await.unwrap();
    store.delete(&owner, proposed.memory_id).await.unwrap();
    let global = service
        .capture(
            owner.clone(),
            MemoryKind::Preference,
            "Prefers tea".to_owned(),
            MemoryProvenance::UserAuthored,
            None,
            now,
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
            .capture_scoped(
                owner.clone(),
                MemoryScopeKind::Global,
                Some("trip-1".to_owned()),
                MemoryKind::Note,
                "Invalid scope".to_owned(),
                MemoryProvenance::UserAuthored,
                None,
                now,
            )
            .await,
        Err(MemoryServiceError::Item(
            agent_core::memory::MemoryItemError::InvalidScope
        ))
    ));
}
