use agent_core::identity::AgentDid;
use agent_core::memory::{
    redact_memory_content, MemoryItem, MemoryItemError, MemoryKind, MemoryProvenance, MemoryQuery,
    MemoryQueryError, MemoryScopeKind, MemorySensitivity, MemoryStatus, MAX_MEMORY_QUERY_LIMIT,
};
use chrono::{TimeDelta, TimeZone, Utc};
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

#[test]
fn legacy_memory_json_defaults_to_active_global_memory() {
    let now = Utc.with_ymd_and_hms(2026, 12, 12, 8, 0, 0).unwrap();
    let item = MemoryItem::new(
        did("did:web:agent.example"),
        MemoryKind::Fact,
        "Lives in Shanghai".to_owned(),
        MemoryProvenance::UserAuthored,
        None,
        now,
    )
    .unwrap();
    let mut legacy = serde_json::to_value(&item).unwrap();
    let object = legacy.as_object_mut().unwrap();
    for key in [
        "scope_kind",
        "scope_id",
        "status",
        "confidence",
        "valid_from",
        "valid_to",
        "supersedes_id",
        "pinned",
        "origin_device_id",
        "revision",
        "sensitivity",
        "redacted",
    ] {
        object.remove(key);
    }
    let decoded: MemoryItem = serde_json::from_value(legacy).unwrap();
    assert_eq!(decoded.status, MemoryStatus::Active);
    assert_eq!(decoded.scope_kind, MemoryScopeKind::Global);
    assert_eq!(decoded.confidence, 1.0);
    assert_eq!(decoded.valid_to, None);
    assert!(!decoded.pinned);
    assert_eq!(decoded.revision, 0);
    assert_eq!(decoded.sensitivity, MemorySensitivity::Normal);
    assert!(!decoded.redacted);
}

#[test]
fn validates_scope_confidence_validity_and_supersession() {
    let now = Utc.with_ymd_and_hms(2026, 12, 12, 8, 0, 0).unwrap();
    let mut item = MemoryItem::new(
        did("did:web:agent.example"),
        MemoryKind::Preference,
        "Window seat".to_owned(),
        MemoryProvenance::UserAuthored,
        None,
        now,
    )
    .unwrap();
    item.scope_kind = MemoryScopeKind::Trip;
    assert_eq!(item.validate(), Err(MemoryItemError::InvalidScope));
    item.scope_id = Some("trip-1".into());
    assert!(item.validate().is_ok());
    item.scope_kind = MemoryScopeKind::Global;
    item.scope_id = Some("trip-1".into());
    assert_eq!(item.validate(), Err(MemoryItemError::InvalidScope));
    item.scope_id = None;
    item.confidence = 1.5;
    assert_eq!(item.validate(), Err(MemoryItemError::InvalidConfidence));
    item.confidence = 0.8;
    item.valid_from = Some(now + TimeDelta::days(2));
    item.valid_to = Some(now + TimeDelta::days(1));
    assert_eq!(item.validate(), Err(MemoryItemError::InvalidValidity));
    item.valid_from = None;
    item.valid_to = Some(now + TimeDelta::days(1));
    assert!(item.is_valid_at(now));
    assert!(!item.is_valid_at(now + TimeDelta::days(2)));
}

#[test]
fn query_carries_optional_as_of_without_changing_legacy_encoding() {
    let now = Utc.with_ymd_and_hms(2026, 12, 12, 8, 0, 0).unwrap();
    let query = MemoryQuery::new("facts".to_owned(), 5).unwrap().at(now);
    assert_eq!(query.as_of, Some(now));
    assert_eq!(
        serde_json::to_value(&query).unwrap(),
        json!({"text": "facts", "limit": 5, "as_of": "2026-12-12T08:00:00Z"})
    );
}

#[test]
fn query_scope_filter_is_validated_and_omitted_when_unset() {
    let query = MemoryQuery::new("window".to_owned(), 5).unwrap();
    assert_eq!(
        serde_json::to_value(&query).unwrap(),
        json!({"text": "window", "limit": 5})
    );
    let scoped = query
        .clone()
        .with_scope(MemoryScopeKind::Trip, Some("trip-1".to_owned()));
    assert!(scoped.validate().is_ok());
    assert_eq!(
        serde_json::to_value(&scoped).unwrap(),
        json!({
            "text": "window",
            "limit": 5,
            "scope_kind": "trip",
            "scope_id": "trip-1"
        })
    );
    assert_eq!(
        MemoryQuery::new("window".to_owned(), 5)
            .unwrap()
            .with_scope(MemoryScopeKind::Trip, None)
            .validate(),
        Err(MemoryQueryError::InvalidScope)
    );
    assert_eq!(
        MemoryQuery::new("window".to_owned(), 5)
            .unwrap()
            .with_scope(MemoryScopeKind::Global, Some("trip-1".to_owned()))
            .validate(),
        Err(MemoryQueryError::InvalidScope)
    );
    assert_eq!(
        MemoryQuery {
            text: "window".to_owned(),
            limit: 5,
            as_of: None,
            scope_kind: None,
            scope_id: Some("trip-1".to_owned()),
            kind: None,
            status: None,
        }
        .validate(),
        Err(MemoryQueryError::InvalidScope)
    );
}

#[test]
fn redacts_common_secret_tokens_and_enforces_secret_reference_source() {
    let (redacted, changed) = redact_memory_content(
        "api_key=sk-123456 password=hunter2 Authorization: Bearer abc.def contact=alice@example.com",
    );
    assert!(changed);
    assert!(redacted.contains("api_key=[REDACTED]"));
    assert!(redacted.contains("password=[REDACTED]"));
    assert!(redacted.contains("[REDACTED]"));
    assert!(!redacted.contains("sk-123456"));
    assert!(!redacted.contains("hunter2"));
    assert!(!redacted.contains("abc.def"));
    assert!(redacted.contains("contact=alice@example.com"));
    let (same, changed) = redact_memory_content("Prefers window seats and green tea");
    assert_eq!(same, "Prefers window seats and green tea");
    assert!(!changed);

    let now = Utc.with_ymd_and_hms(2026, 12, 30, 8, 0, 0).unwrap();
    let mut item = MemoryItem::new(
        did("did:web:agent.example"),
        MemoryKind::Note,
        "Vault pointer".to_owned(),
        MemoryProvenance::Imported,
        None,
        now,
    )
    .unwrap();
    item.sensitivity = MemorySensitivity::SecretRef;
    assert_eq!(
        item.validate(),
        Err(MemoryItemError::SecretRefRequiresSource)
    );
    item.source_ref = Some("vault:travel/passport".to_owned());
    item.redacted = true;
    item.validate().unwrap();
    assert_eq!(
        serde_json::to_value(&item).unwrap()["sensitivity"],
        "secret_ref"
    );
}
