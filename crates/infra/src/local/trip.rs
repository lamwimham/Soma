use agent_core::identity::AgentDid;
use agent_core::trip::{
    Trip, TripBooking, TripBookingId, TripEvent, TripEventId, TripId, TripItineraryItem,
    TripItineraryItemId, TripStore, TripStoreError, TripTask, TripTaskId, TripTraveler,
    TripTravelerId, MAX_TRIP_LIST_LIMIT,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use uuid::Uuid;

use super::SqliteAgentStore;

#[async_trait]
impl TripStore for SqliteAgentStore {
    async fn create_trip(&self, trip: Trip) -> Result<(), TripStoreError> {
        trip.validate()?;
        let trip = trip.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_absent(tx, &trip.agent_did, trip.trip_id)?;
                let record = encode(&trip)?;
                tx.execute(
                    "INSERT INTO trips
                         (agent_did, trip_id, record, updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        trip.agent_did.as_str(),
                        uuid_string(trip.trip_id),
                        record,
                        trip.updated_at.timestamp(),
                        trip.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn update_trip(&self, trip: Trip) -> Result<(), TripStoreError> {
        trip.validate()?;
        let trip = trip.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                let record = encode(&trip)?;
                let updated = tx
                    .execute(
                        "UPDATE trips
                         SET record = ?3, updated_seconds = ?4, updated_nanos = ?5
                         WHERE agent_did = ?1 AND trip_id = ?2",
                        params![
                            trip.agent_did.as_str(),
                            uuid_string(trip.trip_id),
                            record,
                            trip.updated_at.timestamp(),
                            trip.updated_at.timestamp_subsec_nanos(),
                        ],
                    )
                    .map_err(|_| unavailable())?;
                if updated == 0 {
                    return Err(TripStoreError::NotFound);
                }
                Ok(())
            })
        })
        .await
    }

    async fn get_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<Trip, TripStoreError> {
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            get_trip_in(connection, &agent_did, trip_id)
        })
        .await
    }

    async fn list_trips(
        &self,
        agent_did: &AgentDid,
        limit: usize,
    ) -> Result<Vec<Trip>, TripStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            let mut stmt = connection
                .prepare_cached(
                    "SELECT record FROM trips
                     WHERE agent_did = ?1
                     ORDER BY updated_seconds DESC, updated_nanos DESC, trip_id
                     LIMIT ?2",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), limit])
                .map_err(|_| unavailable())?;
            let mut trips = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let record: String = row.get(0).map_err(|_| unavailable())?;
                trips.push(decode_trip(&agent_did, &record)?);
            }
            Ok(trips)
        })
        .await
    }

    async fn delete_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<(), TripStoreError> {
        let agent_did = agent_did.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_exists(tx, &agent_did, trip_id)?;
                // 同一事务清除关联 trip 作用域记忆，FTS 触发器同步清理索引。
                tx.execute(
                    "DELETE FROM memory_items
                     WHERE agent_did = ?1
                       AND COALESCE(json_extract(record, '$.scope_kind'), 'global') = 'trip'
                       AND json_extract(record, '$.scope_id') = ?2",
                    params![agent_did.as_str(), uuid_string(trip_id)],
                )
                .map_err(|_| unavailable())?;
                tx.execute(
                    "DELETE FROM trips WHERE agent_did = ?1 AND trip_id = ?2",
                    params![agent_did.as_str(), uuid_string(trip_id)],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn upsert_traveler(&self, traveler: TripTraveler) -> Result<(), TripStoreError> {
        traveler.validate()?;
        let traveler = traveler.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_exists(tx, &traveler.agent_did, traveler.trip_id)?;
                let record = encode(&traveler)?;
                tx.execute(
                    "INSERT INTO trip_travelers
                         (agent_did, trip_id, traveler_id, record, updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (agent_did, trip_id, traveler_id) DO UPDATE SET
                         record = excluded.record,
                         updated_seconds = excluded.updated_seconds,
                         updated_nanos = excluded.updated_nanos",
                    params![
                        traveler.agent_did.as_str(),
                        uuid_string(traveler.trip_id),
                        uuid_string(traveler.traveler_id),
                        record,
                        traveler.updated_at.timestamp(),
                        traveler.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn list_travelers(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripTraveler>, TripStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            ensure_trip_exists(connection, &agent_did, trip_id)?;
            let mut stmt = connection
                .prepare_cached(
                    "SELECT traveler_id, record FROM trip_travelers
                     WHERE agent_did = ?1 AND trip_id = ?2
                     ORDER BY json_extract(record, '$.name'), traveler_id
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), uuid_string(trip_id), limit])
                .map_err(|_| unavailable())?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                items.push(decode_traveler(&agent_did, trip_id, &id, &record)?);
            }
            Ok(items)
        })
        .await
    }

    async fn upsert_itinerary_item(&self, item: TripItineraryItem) -> Result<(), TripStoreError> {
        item.validate()?;
        let item = item.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_exists(tx, &item.agent_did, item.trip_id)?;
                let record = encode(&item)?;
                tx.execute(
                    "INSERT INTO trip_itinerary_items
                         (agent_did, trip_id, itinerary_item_id, record, starts_at, position,
                          updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT (agent_did, trip_id, itinerary_item_id) DO UPDATE SET
                         record = excluded.record,
                         starts_at = excluded.starts_at,
                         position = excluded.position,
                         updated_seconds = excluded.updated_seconds,
                         updated_nanos = excluded.updated_nanos",
                    params![
                        item.agent_did.as_str(),
                        uuid_string(item.trip_id),
                        uuid_string(item.itinerary_item_id),
                        record,
                        item.starts_at.map(sort_timestamp),
                        i64::from(item.position),
                        item.updated_at.timestamp(),
                        item.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn list_itinerary_items(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripItineraryItem>, TripStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            ensure_trip_exists(connection, &agent_did, trip_id)?;
            let mut stmt = connection
                .prepare_cached(
                    "SELECT itinerary_item_id, record FROM trip_itinerary_items
                     WHERE agent_did = ?1 AND trip_id = ?2
                     ORDER BY (starts_at IS NULL), starts_at, position, itinerary_item_id
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), uuid_string(trip_id), limit])
                .map_err(|_| unavailable())?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                items.push(decode_itinerary(&agent_did, trip_id, &id, &record)?);
            }
            Ok(items)
        })
        .await
    }

    async fn upsert_booking(&self, booking: TripBooking) -> Result<(), TripStoreError> {
        booking.validate()?;
        let booking = booking.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_exists(tx, &booking.agent_did, booking.trip_id)?;
                let record = encode(&booking)?;
                tx.execute(
                    "INSERT INTO trip_bookings
                         (agent_did, trip_id, booking_id, record, starts_at,
                          updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT (agent_did, trip_id, booking_id) DO UPDATE SET
                         record = excluded.record,
                         starts_at = excluded.starts_at,
                         updated_seconds = excluded.updated_seconds,
                         updated_nanos = excluded.updated_nanos",
                    params![
                        booking.agent_did.as_str(),
                        uuid_string(booking.trip_id),
                        uuid_string(booking.booking_id),
                        record,
                        booking.starts_at.map(sort_timestamp),
                        booking.updated_at.timestamp(),
                        booking.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn list_bookings(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripBooking>, TripStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            ensure_trip_exists(connection, &agent_did, trip_id)?;
            let mut stmt = connection
                .prepare_cached(
                    "SELECT booking_id, record FROM trip_bookings
                     WHERE agent_did = ?1 AND trip_id = ?2
                     ORDER BY (starts_at IS NULL), starts_at, booking_id
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), uuid_string(trip_id), limit])
                .map_err(|_| unavailable())?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                items.push(decode_booking(&agent_did, trip_id, &id, &record)?);
            }
            Ok(items)
        })
        .await
    }

    async fn upsert_task(&self, task: TripTask) -> Result<(), TripStoreError> {
        task.validate()?;
        let task = task.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_exists(tx, &task.agent_did, task.trip_id)?;
                let record = encode(&task)?;
                tx.execute(
                    "INSERT INTO trip_tasks
                         (agent_did, trip_id, task_id, record, due_at,
                          updated_seconds, updated_nanos)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT (agent_did, trip_id, task_id) DO UPDATE SET
                         record = excluded.record,
                         due_at = excluded.due_at,
                         updated_seconds = excluded.updated_seconds,
                         updated_nanos = excluded.updated_nanos",
                    params![
                        task.agent_did.as_str(),
                        uuid_string(task.trip_id),
                        uuid_string(task.task_id),
                        record,
                        task.due_at.map(sort_timestamp),
                        task.updated_at.timestamp(),
                        task.updated_at.timestamp_subsec_nanos(),
                    ],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn list_tasks(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripTask>, TripStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            ensure_trip_exists(connection, &agent_did, trip_id)?;
            let mut stmt = connection
                .prepare_cached(
                    "SELECT task_id, record FROM trip_tasks
                     WHERE agent_did = ?1 AND trip_id = ?2
                     ORDER BY (due_at IS NULL), due_at, task_id
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), uuid_string(trip_id), limit])
                .map_err(|_| unavailable())?;
            let mut items = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                items.push(decode_task(&agent_did, trip_id, &id, &record)?);
            }
            Ok(items)
        })
        .await
    }

    async fn append_event(&self, event: TripEvent) -> Result<(), TripStoreError> {
        event.validate()?;
        let event = event.clone();
        self.run(unavailable, move |connection| {
            write(connection, |tx| {
                ensure_trip_exists(tx, &event.agent_did, event.trip_id)?;
                if event_exists(tx, &event.agent_did, event.event_id)? {
                    return Err(TripStoreError::AlreadyExists);
                }
                let record = encode(&event)?;
                tx.execute(
                    "INSERT INTO trip_events
                         (agent_did, trip_id, event_id, record, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        event.agent_did.as_str(),
                        uuid_string(event.trip_id),
                        uuid_string(event.event_id),
                        record,
                        sort_timestamp(event.created_at),
                    ],
                )
                .map_err(|_| unavailable())?;
                Ok(())
            })
        })
        .await
    }

    async fn list_events(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripEvent>, TripStoreError> {
        validate_limit(limit)?;
        let agent_did = agent_did.clone();
        self.read(unavailable, move |connection| {
            ensure_trip_exists(connection, &agent_did, trip_id)?;
            let mut stmt = connection
                .prepare_cached(
                    "SELECT event_id, record FROM trip_events
                     WHERE agent_did = ?1 AND trip_id = ?2
                     ORDER BY seq DESC
                     LIMIT ?3",
                )
                .map_err(|_| unavailable())?;
            let mut rows = stmt
                .query(params![agent_did.as_str(), uuid_string(trip_id), limit])
                .map_err(|_| unavailable())?;
            let mut events = Vec::new();
            while let Some(row) = rows.next().map_err(|_| unavailable())? {
                let id: String = row.get(0).map_err(|_| unavailable())?;
                let record: String = row.get(1).map_err(|_| unavailable())?;
                events.push(decode_event(&agent_did, trip_id, &id, &record)?);
            }
            Ok(events)
        })
        .await
    }
}

fn write<T>(
    connection: &mut Connection,
    operation: impl FnOnce(&Connection) -> Result<T, TripStoreError>,
) -> Result<T, TripStoreError> {
    let tx = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| unavailable())?;
    let output = operation(&tx)?;
    tx.commit().map_err(|_| unavailable())?;
    Ok(output)
}

fn get_trip_in(
    connection: &Connection,
    agent_did: &AgentDid,
    trip_id: TripId,
) -> Result<Trip, TripStoreError> {
    let record: String = connection
        .query_row(
            "SELECT record FROM trips WHERE agent_did = ?1 AND trip_id = ?2",
            params![agent_did.as_str(), uuid_string(trip_id)],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| unavailable())?
        .ok_or(TripStoreError::NotFound)?;
    decode_trip(agent_did, &record)
}

fn ensure_trip_absent(
    connection: &Connection,
    agent_did: &AgentDid,
    trip_id: TripId,
) -> Result<(), TripStoreError> {
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM trips WHERE agent_did = ?1 AND trip_id = ?2)",
            params![agent_did.as_str(), uuid_string(trip_id)],
            |row| row.get(0),
        )
        .map_err(|_| unavailable())?;
    if exists {
        Err(TripStoreError::AlreadyExists)
    } else {
        Ok(())
    }
}

fn ensure_trip_exists(
    connection: &Connection,
    agent_did: &AgentDid,
    trip_id: TripId,
) -> Result<(), TripStoreError> {
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM trips WHERE agent_did = ?1 AND trip_id = ?2)",
            params![agent_did.as_str(), uuid_string(trip_id)],
            |row| row.get(0),
        )
        .map_err(|_| unavailable())?;
    if exists {
        Ok(())
    } else {
        Err(TripStoreError::NotFound)
    }
}

fn event_exists(
    connection: &Connection,
    agent_did: &AgentDid,
    event_id: TripEventId,
) -> Result<bool, TripStoreError> {
    connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM trip_events WHERE agent_did = ?1 AND event_id = ?2)",
            params![agent_did.as_str(), uuid_string(event_id)],
            |row| row.get(0),
        )
        .map_err(|_| unavailable())
}

fn encode<T: serde::Serialize>(value: &T) -> Result<String, TripStoreError> {
    serde_json::to_string(value).map_err(|_| unavailable())
}

fn decode_record<T: DeserializeOwned>(record: &str) -> Result<T, TripStoreError> {
    serde_json::from_str(record).map_err(|_| unavailable())
}

fn decode_id<T: From<Uuid>>(value: &str) -> Result<T, TripStoreError> {
    Uuid::parse_str(value)
        .map(T::from)
        .map_err(|_| unavailable())
}

fn decode_trip(agent_did: &AgentDid, record: &str) -> Result<Trip, TripStoreError> {
    let trip: Trip = decode_record(record)?;
    if &trip.agent_did != agent_did {
        return Err(unavailable());
    }
    trip.validate().map_err(TripStoreError::from)?;
    Ok(trip)
}

fn decode_traveler(
    agent_did: &AgentDid,
    trip_id: TripId,
    id: &str,
    record: &str,
) -> Result<TripTraveler, TripStoreError> {
    let traveler: TripTraveler = decode_record(record)?;
    if &traveler.agent_did != agent_did
        || traveler.trip_id != trip_id
        || traveler.traveler_id != decode_id::<TripTravelerId>(id)?
    {
        return Err(unavailable());
    }
    traveler.validate().map_err(TripStoreError::from)?;
    Ok(traveler)
}

fn decode_itinerary(
    agent_did: &AgentDid,
    trip_id: TripId,
    id: &str,
    record: &str,
) -> Result<TripItineraryItem, TripStoreError> {
    let item: TripItineraryItem = decode_record(record)?;
    if &item.agent_did != agent_did
        || item.trip_id != trip_id
        || item.itinerary_item_id != decode_id::<TripItineraryItemId>(id)?
    {
        return Err(unavailable());
    }
    item.validate().map_err(TripStoreError::from)?;
    Ok(item)
}

fn decode_booking(
    agent_did: &AgentDid,
    trip_id: TripId,
    id: &str,
    record: &str,
) -> Result<TripBooking, TripStoreError> {
    let booking: TripBooking = decode_record(record)?;
    if &booking.agent_did != agent_did
        || booking.trip_id != trip_id
        || booking.booking_id != decode_id::<TripBookingId>(id)?
    {
        return Err(unavailable());
    }
    booking.validate().map_err(TripStoreError::from)?;
    Ok(booking)
}

fn decode_task(
    agent_did: &AgentDid,
    trip_id: TripId,
    id: &str,
    record: &str,
) -> Result<TripTask, TripStoreError> {
    let task: TripTask = decode_record(record)?;
    if &task.agent_did != agent_did
        || task.trip_id != trip_id
        || task.task_id != decode_id::<TripTaskId>(id)?
    {
        return Err(unavailable());
    }
    task.validate().map_err(TripStoreError::from)?;
    Ok(task)
}

fn decode_event(
    agent_did: &AgentDid,
    trip_id: TripId,
    id: &str,
    record: &str,
) -> Result<TripEvent, TripStoreError> {
    let event: TripEvent = decode_record(record)?;
    if &event.agent_did != agent_did
        || event.trip_id != trip_id
        || event.event_id != decode_id::<TripEventId>(id)?
    {
        return Err(unavailable());
    }
    event.validate().map_err(TripStoreError::from)?;
    Ok(event)
}

fn validate_limit(limit: usize) -> Result<(), TripStoreError> {
    if (1..=MAX_TRIP_LIST_LIMIT).contains(&limit) {
        Ok(())
    } else {
        Err(TripStoreError::InvalidLimit)
    }
}

fn uuid_string(id: impl Into<Uuid>) -> String {
    id.into().to_string()
}

fn sort_timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn unavailable() -> TripStoreError {
    TripStoreError::Storage("local SQLite store".into())
}
