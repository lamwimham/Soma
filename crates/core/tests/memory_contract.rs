use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryItem, MemoryKind, MemoryProvenance, MemoryQuery, MemoryQueryError, MAX_MEMORY_QUERY_LIMIT,
};
use chrono::{TimeZone, Utc};
use serde_json::json;

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

#[test]
fn memory_item_preserves_identity_provenance_and_utc_timestamps() {
    let now = Utc.with_ymd_and_hms(2026, 12, 12, 8, 0, 0).unwrap();
    let item = MemoryItem::new(
        did("did:web:agent.example"),
        MemoryKind::Preference,
        "Prefers concise responses".to_owned(),
        MemoryProvenance::UserAuthored,
        Some("conversation:123".to_owned()),
        now,
    )
    .unwrap();

    let encoded = serde_json::to_value(&item).unwrap();
    assert_eq!(encoded["kind"], "preference");
    assert_eq!(encoded["provenance"]["type"], "user_authored");
    assert_eq!(encoded["agent_did"], "did:web:agent.example");
    assert_eq!(encoded["created_at"], "2026-12-12T08:00:00Z");
    assert_eq!(serde_json::from_value::<MemoryItem>(encoded).unwrap(), item);
}

#[test]
fn rejects_empty_content_and_source_references() {
    let now = Utc::now();
    assert!(MemoryItem::new(
        did("did:web:agent.example"),
        MemoryKind::Fact,
        "  ".to_owned(),
        MemoryProvenance::AgentConfirmed,
        None,
        now,
    )
    .is_err());
    assert!(MemoryItem::new(
        did("did:web:agent.example"),
        MemoryKind::Fact,
        "valid".to_owned(),
        MemoryProvenance::Imported,
        Some("  ".to_owned()),
        now,
    )
    .is_err());
}

#[test]
fn bounds_search_queries_before_the_adapter() {
    assert_eq!(
        MemoryQuery::new("  ".to_owned(), 1).unwrap_err(),
        MemoryQueryError::EmptyText
    );
    assert_eq!(
        MemoryQuery::new("facts".to_owned(), 0).unwrap_err(),
        MemoryQueryError::InvalidLimit
    );
    assert_eq!(
        MemoryQuery::new("facts".to_owned(), MAX_MEMORY_QUERY_LIMIT + 1).unwrap_err(),
        MemoryQueryError::InvalidLimit
    );
    let query = MemoryQuery::new("facts".to_owned(), 10).unwrap();
    assert_eq!(
        serde_json::to_value(query).unwrap(),
        json!({"text":"facts","limit":10})
    );
}
