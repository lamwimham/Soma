use std::path::PathBuf;

use agent_app::memory::{MemoryDraft, MemoryService};
use agent_app::trip::{TripOperation, TripOperationResult, TripService, TripServiceError};
use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryItemError, MemoryKind, MemoryProvenance, MemoryQuery, MemoryScopeKind, MemoryStatus,
    MemoryStore,
};
use agent_core::trip::{
    TripBooking, TripBookingKind, TripEvent, TripEventKind, TripItineraryItem,
    TripItineraryItemStatus, TripStatus, TripStore, TripStoreError, TripTask, TripTaskStatus,
    TripTraveler, TripTravelerId, TripValidationError, MAX_TRIP_LIST_LIMIT,
};
use agent_infra::local::SqliteAgentStore;
use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use uuid::Uuid;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soma-trip-test-{}", Uuid::now_v7()));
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
async fn persists_trip_aggregate_children_events_and_enforces_agent_scope() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:agent");
    let other = did("did:example:other");
    let service = TripService::new(&store, &store);

    let mut trip = service
        .create_trip(owner.clone(), "Tokyo spring trip", now())
        .await
        .unwrap();
    trip.destination = Some("Tokyo".to_owned());
    trip.starts_at = Some(now() + TimeDelta::days(1));
    trip.ends_at = Some(now() + TimeDelta::days(5));
    trip.timezone = Some("Asia/Tokyo".to_owned());
    let trip = service
        .update_trip(trip, now() + TimeDelta::seconds(1))
        .await
        .unwrap();
    assert_eq!(trip.updated_at, now() + TimeDelta::seconds(1));

    let second = service
        .create_trip(
            owner.clone(),
            "Lisbon summer",
            now() + TimeDelta::seconds(2),
        )
        .await
        .unwrap();
    assert_eq!(
        service
            .list_trips(&owner, 10)
            .await
            .unwrap()
            .iter()
            .map(|item| item.trip_id)
            .collect::<Vec<_>>(),
        vec![second.trip_id, trip.trip_id]
    );
    assert!(matches!(
        service.list_trips(&other, 10).await.unwrap().as_slice(),
        []
    ));
    assert!(matches!(
        service.get_trip(&other, trip.trip_id).await,
        Err(TripServiceError::Store(TripStoreError::NotFound))
    ));
    assert!(matches!(
        service.list_trips(&owner, MAX_TRIP_LIST_LIMIT + 1).await,
        Err(TripServiceError::Store(TripStoreError::InvalidLimit))
    ));
    assert!(matches!(
        service.create_trip(owner.clone(), " ", now()).await,
        Err(TripServiceError::Validation(
            TripValidationError::EmptyField("trip title")
        ))
    ));

    let traveler = TripTraveler::new(owner.clone(), trip.trip_id, "Zoe", now()).unwrap();
    let traveler = service
        .save_traveler(traveler, now() + TimeDelta::seconds(3))
        .await
        .unwrap();
    let other_traveler = TripTraveler::new(owner.clone(), trip.trip_id, "Alex", now()).unwrap();
    service.save_traveler(other_traveler, now()).await.unwrap();
    let mut traveler = traveler;
    traveler.relationship = Some("partner".to_owned());
    let traveler = service
        .save_traveler(traveler, now() + TimeDelta::seconds(4))
        .await
        .unwrap();
    assert_eq!(
        service
            .list_travelers(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Alex", "Zoe"]
    );
    assert_eq!(
        service
            .list_travelers(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .into_iter()
            .find(|item| item.traveler_id == traveler.traveler_id)
            .unwrap()
            .relationship
            .as_deref(),
        Some("partner")
    );

    let mut evening =
        TripItineraryItem::new(owner.clone(), trip.trip_id, "Dinner", 2, now()).unwrap();
    evening.starts_at = Some(now() + TimeDelta::hours(20));
    evening.ends_at = Some(now() + TimeDelta::hours(22));
    let _evening = service.save_itinerary_item(evening, now()).await.unwrap();
    let untimed =
        TripItineraryItem::new(owner.clone(), trip.trip_id, "Free time", 0, now()).unwrap();
    service.save_itinerary_item(untimed, now()).await.unwrap();
    let afternoon =
        TripItineraryItem::new(owner.clone(), trip.trip_id, "Museum", 1, now()).unwrap();
    let mut afternoon = afternoon;
    afternoon.starts_at = Some(now() + TimeDelta::hours(4));
    afternoon.ends_at = Some(now() + TimeDelta::hours(7));
    afternoon.status = TripItineraryItemStatus::Confirmed;
    service
        .save_itinerary_item(afternoon.clone(), now() + TimeDelta::seconds(5))
        .await
        .unwrap();
    assert_eq!(
        service
            .list_itinerary_items(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Museum", "Dinner", "Free time"]
    );

    let mut flight = TripBooking::new(
        owner.clone(),
        trip.trip_id,
        TripBookingKind::Flight,
        "Outbound",
        now(),
    )
    .unwrap();
    flight.starts_at = Some(now() + TimeDelta::days(1));
    flight.ends_at = Some(now() + TimeDelta::days(1) + TimeDelta::hours(3));
    flight.provider = Some("Example Air".to_owned());
    flight.confirmation_ref = Some("ABC123".to_owned());
    service.save_booking(flight, now()).await.unwrap();
    let mut hotel = TripBooking::new(
        owner.clone(),
        trip.trip_id,
        TripBookingKind::Lodging,
        "Hotel",
        now(),
    )
    .unwrap();
    hotel.starts_at = Some(now() + TimeDelta::days(2));
    service.save_booking(hotel, now()).await.unwrap();
    assert_eq!(
        service
            .list_bookings(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Outbound", "Hotel"]
    );

    let mut later = TripTask::new(owner.clone(), trip.trip_id, "Pack", now()).unwrap();
    later.due_at = Some(now() + TimeDelta::days(2));
    service.save_task(later, now()).await.unwrap();
    let mut due = TripTask::new(owner.clone(), trip.trip_id, "Buy JR pass", now()).unwrap();
    due.due_at = Some(now() + TimeDelta::days(1));
    let mut due = service.save_task(due, now()).await.unwrap();
    due.status = TripTaskStatus::Done;
    service
        .save_task(due, now() + TimeDelta::seconds(6))
        .await
        .unwrap();
    assert_eq!(
        service
            .list_tasks(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .iter()
            .map(|item| (item.title.as_str(), item.status))
            .collect::<Vec<_>>(),
        vec![
            ("Buy JR pass", TripTaskStatus::Done),
            ("Pack", TripTaskStatus::Open)
        ]
    );

    let first_event = TripEvent::new(
        owner.clone(),
        trip.trip_id,
        TripEventKind::TripCreated,
        serde_json::json!({"title": trip.title}),
        now(),
    )
    .unwrap();
    let second_event = TripEvent::new(
        owner.clone(),
        trip.trip_id,
        TripEventKind::BookingUpdated,
        serde_json::json!({"booking_id": "outbound"}),
        now() + TimeDelta::minutes(1),
    )
    .unwrap();
    service.record_event(first_event.clone()).await.unwrap();
    service.record_event(second_event.clone()).await.unwrap();
    assert!(matches!(
        service.record_event(first_event.clone()).await,
        Err(TripServiceError::Store(TripStoreError::AlreadyExists))
    ));
    assert_eq!(
        service
            .list_events(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .into_iter()
            .map(|item| item.event_id)
            .collect::<Vec<_>>(),
        vec![second_event.event_id, first_event.event_id]
    );

    // 子记录与事件按 Agent 隔离。
    assert!(matches!(
        service.list_travelers(&other, trip.trip_id, 10).await,
        Err(TripServiceError::Store(TripStoreError::NotFound))
    ));
    let mut foreign_traveler =
        TripTraveler::new(other.clone(), trip.trip_id, "Mallory", now()).unwrap();
    foreign_traveler.updated_at = now();
    assert!(matches!(
        store.upsert_traveler(foreign_traveler).await,
        Err(TripStoreError::NotFound)
    ));
    assert!(matches!(
        service
            .save_booking(
                TripBooking::new(
                    owner.clone(),
                    trip.trip_id,
                    TripBookingKind::Other,
                    "No start",
                    now()
                )
                .unwrap(),
                now()
            )
            .await
            .is_ok(),
        true
    ));

    drop(service);
    drop(store);
    let reopened = db.open();
    let service = TripService::new(&reopened, &reopened);
    let loaded = service.get_trip(&owner, trip.trip_id).await.unwrap();
    assert_eq!(loaded, trip);
    assert_eq!(
        service
            .list_itinerary_items(&owner, trip.trip_id, 10)
            .await
            .unwrap()[0]
            .status,
        TripItineraryItemStatus::Confirmed
    );
    assert_eq!(
        service
            .list_events(&owner, trip.trip_id, 10)
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn trip_memory_survives_archive_is_deleted_with_trip_and_stays_agent_scoped() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:agent");
    let other = did("did:example:other");
    let trips = TripService::new(&store, &store);
    let memory = MemoryService::new(&store);

    let trip = trips
        .create_trip(owner.clone(), "Kyoto trip", now())
        .await
        .unwrap();
    let other_trip = trips
        .create_trip(owner.clone(), "Osaka trip", now())
        .await
        .unwrap();
    let global = memory
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Prefers tea".to_owned(),
                MemoryProvenance::UserAuthored,
                now(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let trip_memory = trips
        .capture_trip_memory(
            owner.clone(),
            trip.trip_id,
            MemoryKind::Constraint,
            "Needs vegetarian meals on flight".to_owned(),
            MemoryProvenance::UserAuthored,
            Some("turn:1".to_owned()),
            now(),
        )
        .await
        .unwrap();
    assert_eq!(trip_memory.scope_kind, MemoryScopeKind::Trip);
    assert_eq!(
        trip_memory.scope_id.as_deref(),
        Some(Uuid::from(trip.trip_id).to_string().as_str())
    );
    let scoped = trips
        .list_trip_memories(&owner, trip.trip_id, MemoryStatus::Active, 10)
        .await
        .unwrap();
    assert_eq!(scoped, vec![trip_memory.clone()]);
    assert!(trips
        .list_trip_memories(&owner, other_trip.trip_id, MemoryStatus::Active, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        trips
            .list_trip_memories(&other, trip.trip_id, MemoryStatus::Active, 10)
            .await,
        Err(TripServiceError::Store(TripStoreError::NotFound))
    ));
    assert!(matches!(
        trips
            .capture_trip_memory(
                other.clone(),
                trip.trip_id,
                MemoryKind::Note,
                "Foreign".to_owned(),
                MemoryProvenance::UserAuthored,
                None,
                now()
            )
            .await,
        Err(TripServiceError::Store(TripStoreError::NotFound))
    ));
    assert!(matches!(
        memory
            .list_scope(
                &owner,
                MemoryScopeKind::Trip,
                None,
                MemoryStatus::Active,
                10
            )
            .await,
        Err(agent_app::memory::MemoryServiceError::Item(
            MemoryItemError::InvalidScope
        ))
    ));
    assert!(matches!(
        memory
            .list_scope(
                &owner,
                MemoryScopeKind::Trip,
                Some(&Uuid::from(trip.trip_id).to_string()),
                MemoryStatus::Active,
                0
            )
            .await,
        Err(agent_app::memory::MemoryServiceError::Query(
            agent_core::memory::MemoryQueryError::InvalidLimit
        ))
    ));

    // 另一个 Agent 使用同一 scope_id 写入记忆，删除本 Agent 行程时不得误删。
    let mut same_id_other_agent = trip.clone();
    same_id_other_agent.agent_did = other.clone();
    store.create_trip(same_id_other_agent).await.unwrap();
    let other_memory = memory
        .capture(
            MemoryDraft::new(
                other.clone(),
                MemoryKind::Note,
                "Other agent trip note".to_owned(),
                MemoryProvenance::UserAuthored,
                now(),
            )
            .with_scope(
                MemoryScopeKind::Trip,
                Some(Uuid::from(trip.trip_id).to_string()),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();

    let archived = trips
        .archive_trip(&owner, trip.trip_id, now() + TimeDelta::minutes(1))
        .await
        .unwrap();
    assert_eq!(archived.status, agent_core::trip::TripStatus::Archived);
    assert_eq!(
        trips
            .list_trip_memories(&owner, trip.trip_id, MemoryStatus::Active, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(matches!(
        trips
            .capture_trip_memory(
                owner.clone(),
                trip.trip_id,
                MemoryKind::Note,
                "Should fail".to_owned(),
                MemoryProvenance::UserAuthored,
                None,
                now()
            )
            .await,
        Err(TripServiceError::TripArchived)
    ));
    assert!(matches!(
        trips
            .save_task(
                TripTask::new(owner.clone(), trip.trip_id, "Blocked", now()).unwrap(),
                now()
            )
            .await,
        Err(TripServiceError::TripArchived)
    ));
    assert!(matches!(
        trips
            .record_event(
                TripEvent::new(
                    owner.clone(),
                    trip.trip_id,
                    TripEventKind::Note,
                    serde_json::json!({"text": "Blocked"}),
                    now()
                )
                .unwrap()
            )
            .await,
        Err(TripServiceError::TripArchived)
    ));

    trips.delete_trip(&owner, trip.trip_id).await.unwrap();
    assert!(matches!(
        store.get_trip(&owner, trip.trip_id).await,
        Err(TripStoreError::NotFound)
    ));
    assert!(matches!(
        store.get(&owner, trip_memory.memory_id).await,
        Err(agent_core::memory::MemoryStoreError::NotFound)
    ));
    assert!(store
        .search(
            &owner,
            &MemoryQuery::new("vegetarian".to_owned(), 10)
                .unwrap()
                .at(now())
        )
        .await
        .unwrap()
        .is_empty());
    assert_eq!(store.get(&owner, global.memory_id).await.unwrap(), global);
    assert_eq!(
        store.get(&other, other_memory.memory_id).await.unwrap(),
        other_memory
    );
    assert_eq!(
        trips
            .list_trip_memories(&owner, other_trip.trip_id, MemoryStatus::Active, 10)
            .await
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn schema_v10_migrates_v9_and_preserves_existing_memory_and_trips_tables() {
    let db = Database::new();
    let agent = did("did:example:agent");
    let memory_id;
    {
        let store = db.open();
        let memory = MemoryService::new(&store);
        let item = memory
            .capture(
                MemoryDraft::new(
                    agent.clone(),
                    MemoryKind::Preference,
                    "Green tea".to_owned(),
                    MemoryProvenance::UserAuthored,
                    now(),
                )
                .with_source_ref(None),
            )
            .await
            .unwrap();
        memory_id = item.memory_id;
    }
    {
        let connection = Connection::open(db.path()).unwrap();
        connection
            .execute_batch(
                "DROP TABLE trip_events;
                 DROP TABLE trip_tasks;
                 DROP TABLE trip_bookings;
                 DROP TABLE trip_itinerary_items;
                 DROP TABLE trip_travelers;
                 DROP TABLE trips;
                 PRAGMA user_version = 9;",
            )
            .unwrap();
    }
    let store = db.open();
    let service = TripService::new(&store, &store);
    let trip = service
        .create_trip(agent.clone(), "Migrated trip", now())
        .await
        .unwrap();
    assert_eq!(service.get_trip(&agent, trip.trip_id).await.unwrap(), trip);
    assert_eq!(
        store.get(&agent, memory_id).await.unwrap().content,
        "Green tea"
    );
    let connection = Connection::open(db.path()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 15);
    let event_table: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'trip_events'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(event_table, 1);
}

#[tokio::test]
async fn scoped_memory_search_filters_global_and_trip_scopes_without_cross_agent_leaks() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:agent");
    let other = did("did:example:other");
    let trips = TripService::new(&store, &store);
    let memory = MemoryService::new(&store);
    let trip = trips
        .create_trip(owner.clone(), "Scope search trip", now())
        .await
        .unwrap();
    let global = memory
        .capture(
            MemoryDraft::new(
                owner.clone(),
                MemoryKind::Preference,
                "Window seat globally".to_owned(),
                MemoryProvenance::UserAuthored,
                now(),
            )
            .with_source_ref(None),
        )
        .await
        .unwrap();
    let trip_memory = trips
        .capture_trip_memory(
            owner.clone(),
            trip.trip_id,
            MemoryKind::Preference,
            "Window seat on this trip".to_owned(),
            MemoryProvenance::UserAuthored,
            None,
            now(),
        )
        .await
        .unwrap();
    let trip_scope_id = Uuid::from(trip.trip_id).to_string();
    let trip_query = MemoryQuery::new("window".into(), 10)
        .unwrap()
        .with_scope(MemoryScopeKind::Trip, Some(trip_scope_id.clone()))
        .at(now());
    let trip_hits = store.search(&owner, &trip_query).await.unwrap();
    assert_eq!(
        trip_hits
            .iter()
            .map(|hit| hit.item.memory_id)
            .collect::<Vec<_>>(),
        vec![trip_memory.memory_id]
    );
    let global_hits = store
        .search(
            &owner,
            &MemoryQuery::new("window".into(), 10)
                .unwrap()
                .with_scope(MemoryScopeKind::Global, None)
                .at(now()),
        )
        .await
        .unwrap();
    assert_eq!(
        global_hits
            .iter()
            .map(|hit| hit.item.memory_id)
            .collect::<Vec<_>>(),
        vec![global.memory_id]
    );
    let all_hits = store
        .search(
            &owner,
            &MemoryQuery::new("window".into(), 10).unwrap().at(now()),
        )
        .await
        .unwrap();
    assert_eq!(all_hits.len(), 2);
    assert!(store
        .search(
            &other,
            &MemoryQuery::new("window".into(), 10)
                .unwrap()
                .with_scope(MemoryScopeKind::Trip, Some(trip_scope_id))
                .at(now())
        )
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn trip_service_apply_operation_handles_patch_lookup_and_memory_mutability() {
    let db = Database::new();
    let store = db.open();
    let owner = did("did:example:trip-service-owner");
    let other = did("did:example:trip-service-other");
    let service = TripService::new(&store, &store);
    let created = service
        .apply_operation(
            owner.clone(),
            now(),
            TripOperation::CreateTrip {
                title: "Tokyo".to_owned(),
                destination: Some("Tokyo".to_owned()),
                starts_at: Some(now() + TimeDelta::days(1)),
                ends_at: Some(now() + TimeDelta::days(5)),
                timezone: Some("Asia/Tokyo".to_owned()),
            },
        )
        .await
        .unwrap();
    let TripOperationResult::Trip(trip) = created else {
        panic!("expected trip result");
    };
    let updated = service
        .apply_operation(
            owner.clone(),
            now() + TimeDelta::seconds(1),
            TripOperation::UpdateTrip {
                trip_id: trip.trip_id,
                title: Some("Tokyo spring".to_owned()),
                destination: None,
                starts_at: None,
                ends_at: None,
                timezone: None,
                status: Some(TripStatus::Active),
            },
        )
        .await
        .unwrap();
    let TripOperationResult::Trip(updated) = updated else {
        panic!("expected trip result");
    };
    assert_eq!(updated.title, "Tokyo spring");
    assert_eq!(updated.destination.as_deref(), Some("Tokyo"));
    assert_eq!(updated.status, TripStatus::Active);

    let traveler = service
        .apply_operation(
            owner.clone(),
            now() + TimeDelta::seconds(2),
            TripOperation::SaveTraveler {
                trip_id: trip.trip_id,
                traveler_id: None,
                name: Some("Aya".to_owned()),
                relationship: Some("friend".to_owned()),
                notes: None,
            },
        )
        .await
        .unwrap();
    let TripOperationResult::Traveler(traveler) = traveler else {
        panic!("expected traveler result");
    };
    let patched = service
        .apply_operation(
            owner.clone(),
            now() + TimeDelta::seconds(3),
            TripOperation::SaveTraveler {
                trip_id: trip.trip_id,
                traveler_id: Some(traveler.traveler_id),
                name: Some("Aya Sato".to_owned()),
                relationship: None,
                notes: Some("Vegetarian".to_owned()),
            },
        )
        .await
        .unwrap();
    let TripOperationResult::Traveler(patched) = patched else {
        panic!("expected traveler result");
    };
    assert_eq!(patched.name, "Aya Sato");
    assert_eq!(patched.relationship.as_deref(), Some("friend"));
    assert_eq!(patched.notes.as_deref(), Some("Vegetarian"));
    let saved_traveler_id = patched.traveler_id;

    let missing = TripTravelerId::from(Uuid::now_v7());
    assert!(matches!(
        service
            .apply_operation(
                owner.clone(),
                now() + TimeDelta::seconds(4),
                TripOperation::SaveTraveler {
                    trip_id: trip.trip_id,
                    traveler_id: Some(missing),
                    name: Some("Nobody".to_owned()),
                    relationship: None,
                    notes: None,
                },
            )
            .await,
        Err(TripServiceError::RecordNotFound)
    ));
    assert!(service
        .validate_memory_access(&owner, trip.trip_id, true)
        .await
        .is_ok());
    assert!(matches!(
        service
            .validate_memory_access(&other, trip.trip_id, true)
            .await,
        Err(TripServiceError::Store(TripStoreError::NotFound))
    ));

    service
        .archive_trip(&owner, trip.trip_id, now() + TimeDelta::seconds(5))
        .await
        .unwrap();
    assert!(matches!(
        service
            .apply_operation(
                owner.clone(),
                now() + TimeDelta::seconds(6),
                TripOperation::SaveTraveler {
                    trip_id: trip.trip_id,
                    traveler_id: Some(saved_traveler_id),
                    name: Some("Blocked".to_owned()),
                    relationship: None,
                    notes: None,
                },
            )
            .await,
        Err(TripServiceError::TripArchived)
    ));
    assert!(matches!(
        service
            .validate_memory_access(&owner, trip.trip_id, true)
            .await,
        Err(TripServiceError::TripArchived)
    ));
    assert!(service
        .validate_memory_access(&owner, trip.trip_id, false)
        .await
        .is_ok());
}
