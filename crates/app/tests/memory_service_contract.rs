use agent_app::memory::MemoryService;
use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryId, MemoryItem, MemoryKind, MemoryMatch, MemoryProvenance, MemoryQuery, MemoryStore,
    MemoryStoreError,
};
use async_trait::async_trait;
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
        self.items.lock().unwrap().push(item);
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
            .filter(|item| &item.agent_did == agent_did && item.content.contains(&query.text))
            .take(query.limit)
            .cloned()
            .map(|item| MemoryMatch {
                item,
                relevance: 1.0,
            })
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
