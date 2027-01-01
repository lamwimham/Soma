use std::path::PathBuf;

use agent_app::memory::{MemoryDraft, MemoryService};
use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryKind, MemoryProvenance, MemoryQuery, MemoryScopeKind, MemoryStatus, MemoryStore,
};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-retrieval-test-{}", Uuid::now_v7()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.join("agent.db")
    }

    fn open(&self) -> SqliteAgentStore {
        SqliteAgentStore::open(&self.path()).unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

#[tokio::test]
async fn stores_vectors_roundtrip_and_cascades_on_memory_delete() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:agent");
    let service = MemoryService::new(&store);
    let item = service
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers flights".to_owned(),
                MemoryProvenance::UserAuthored,
                now(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .load_memory_embedding(&owner, item.memory_id, "mock")
            .await
            .unwrap(),
        None
    );
    store
        .save_memory_embedding(&owner, item.memory_id, "mock", &[0.25, -0.5], now())
        .await
        .unwrap();
    assert_eq!(
        store
            .load_memory_embedding(&owner, item.memory_id, "mock")
            .await
            .unwrap(),
        Some(vec![0.25, -0.5])
    );
    assert!(matches!(
        store
            .save_memory_embedding(
                &owner,
                agent_core::memory::MemoryId::from(Uuid::from_u128(404)),
                "mock",
                &[1.0],
                now(),
            )
            .await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));
    store.delete(&owner, item.memory_id).await.unwrap();
    assert_eq!(
        store
            .load_memory_embedding(&owner, item.memory_id, "mock")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn query_filters_kind_status_and_scope_and_migration_v12_adds_vector_table() {
    let db = Database::new();
    let owner = did("did:example:agent");
    let item_id;
    {
        let store = db.open();
        let service = MemoryService::new(&store);
        let item = service
            .capture(
                MemoryDraft::new(
                    owner.clone(),
                    MemoryKind::Constraint,
                    "Needs vegetarian meals".to_owned(),
                    MemoryProvenance::UserAuthored,
                    now(),
                )
                .with_scope(MemoryScopeKind::Trip, Some("trip-1".to_owned()))
                .with_source_ref(None),
            )
            .await
            .unwrap();
        item_id = item.memory_id;
        let candidate = service
            .propose(
                MemoryDraft::new(
                    owner.clone(),
                    MemoryKind::Preference,
                    "Window seat candidate".to_owned(),
                    MemoryProvenance::AgentInferred,
                    now(),
                )
                .with_source_ref(None),
            )
            .await
            .unwrap();
        assert!(store
            .search(
                &owner,
                &MemoryQuery::new("window".into(), 10)
                    .unwrap()
                    .with_status(MemoryStatus::Candidate)
                    .with_kind(MemoryKind::Preference)
                    .at(now())
            )
            .await
            .unwrap()
            .iter()
            .any(|hit| hit.item.memory_id == candidate.memory_id));
        assert!(store
            .search(
                &owner,
                &MemoryQuery::new("vegetarian".into(), 10)
                    .unwrap()
                    .with_scope(MemoryScopeKind::Trip, Some("trip-1".into()))
                    .with_kind(MemoryKind::Constraint)
                    .at(now())
            )
            .await
            .unwrap()
            .iter()
            .any(|hit| hit.item.memory_id == item_id));
        assert!(store
            .search(
                &owner,
                &MemoryQuery::new("vegetarian".into(), 10)
                    .unwrap()
                    .with_kind(MemoryKind::Fact)
                    .at(now())
            )
            .await
            .unwrap()
            .is_empty());
    }
    {
        let connection = Connection::open(db.path()).unwrap();
        connection
            .execute_batch(
                "DROP TABLE memory_embeddings;
                 PRAGMA user_version = 11;",
            )
            .unwrap();
    }
    let store = db.open();
    assert_eq!(
        store.get(&owner, item_id).await.unwrap().content,
        "Needs vegetarian meals"
    );
    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 15);
    let table: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'memory_embeddings'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table, 1);
}
