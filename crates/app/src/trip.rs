use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryItem, MemoryKind, MemoryProvenance, MemoryScopeKind, MemoryStatus, MemoryStore,
};
use agent_core::trip::{
    Trip, TripBooking, TripBookingId, TripBookingKind, TripBookingStatus, TripEvent, TripEventKind,
    TripId, TripItineraryItem, TripItineraryItemId, TripItineraryItemStatus, TripStatus, TripStore,
    TripTask, TripTaskId, TripTaskStatus, TripTraveler, TripTravelerId, TripValidationError,
    MAX_TRIP_LIST_LIMIT,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::memory::{MemoryDraft, MemoryService, MemoryServiceError};

#[derive(Debug, Error)]
pub enum TripServiceError {
    #[error(transparent)]
    Validation(#[from] TripValidationError),
    #[error(transparent)]
    Store(#[from] agent_core::trip::TripStoreError),
    #[error(transparent)]
    Memory(#[from] MemoryServiceError),
    #[error("archived trips are read-only")]
    TripArchived,
    #[error("trip record was not found")]
    RecordNotFound,
}

/// 模型工具与桌面 IPC 共用的 typed 行程写操作。
pub const DEFAULT_TRIP_QUERY_LIMIT: usize = 20;
pub const MAX_TRIP_QUERY_LIMIT: usize = 50;
pub const TRIP_UPDATE_OPERATIONS: [&str; 7] = [
    "create_trip",
    "update_trip",
    "save_traveler",
    "save_itinerary_item",
    "save_booking",
    "save_task",
    "append_event",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum TripOperation {
    CreateTrip {
        title: String,
        #[serde(default)]
        destination: Option<String>,
        #[serde(default)]
        starts_at: Option<DateTime<Utc>>,
        #[serde(default)]
        ends_at: Option<DateTime<Utc>>,
        #[serde(default)]
        timezone: Option<String>,
    },
    UpdateTrip {
        trip_id: TripId,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        destination: Option<String>,
        #[serde(default)]
        starts_at: Option<DateTime<Utc>>,
        #[serde(default)]
        ends_at: Option<DateTime<Utc>>,
        #[serde(default)]
        timezone: Option<String>,
        #[serde(default)]
        status: Option<TripStatus>,
    },
    SaveTraveler {
        trip_id: TripId,
        #[serde(default, alias = "record_id")]
        traveler_id: Option<TripTravelerId>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        relationship: Option<String>,
        #[serde(default)]
        notes: Option<String>,
    },
    SaveItineraryItem {
        trip_id: TripId,
        #[serde(default, alias = "record_id")]
        item_id: Option<TripItineraryItemId>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        starts_at: Option<DateTime<Utc>>,
        #[serde(default)]
        ends_at: Option<DateTime<Utc>>,
        #[serde(default)]
        location: Option<String>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        status: Option<TripItineraryItemStatus>,
        #[serde(default)]
        position: Option<u32>,
    },
    SaveBooking {
        trip_id: TripId,
        #[serde(default, alias = "record_id")]
        booking_id: Option<TripBookingId>,
        #[serde(default)]
        kind: Option<TripBookingKind>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        confirmation_ref: Option<String>,
        #[serde(default)]
        currency: Option<String>,
        #[serde(default)]
        starts_at: Option<DateTime<Utc>>,
        #[serde(default)]
        ends_at: Option<DateTime<Utc>>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        status: Option<TripBookingStatus>,
    },
    SaveTask {
        trip_id: TripId,
        #[serde(default, alias = "record_id")]
        task_id: Option<TripTaskId>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        due_at: Option<DateTime<Utc>>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        status: Option<TripTaskStatus>,
    },
    AppendEvent {
        trip_id: TripId,
        kind: TripEventKind,
        summary: String,
        #[serde(default, alias = "record_id")]
        record_id: Option<Uuid>,
    },
}

#[derive(Debug, Clone)]
pub enum TripOperationResult {
    Trip(Trip),
    Traveler(TripTraveler),
    ItineraryItem(TripItineraryItem),
    Booking(TripBooking),
    Task(TripTask),
    Event(TripEvent),
}

impl TripOperationResult {
    pub fn into_value(self) -> serde_json::Value {
        match self {
            Self::Trip(trip) => serde_json::json!({ "trip": trip }),
            Self::Traveler(traveler) => serde_json::json!({ "traveler": traveler }),
            Self::ItineraryItem(item) => serde_json::json!({ "itinerary_item": item }),
            Self::Booking(booking) => serde_json::json!({ "booking": booking }),
            Self::Task(task) => serde_json::json!({ "task": task }),
            Self::Event(event) => serde_json::json!({ "event": event }),
        }
    }
}

/// 行程用例：协调 TripStore 与 MemoryStore，保证归档后只读、删除时清理 trip 作用域记忆。
pub struct TripService<'a> {
    trips: &'a dyn TripStore,
    memory: &'a dyn MemoryStore,
}

impl<'a> TripService<'a> {
    pub fn new(trips: &'a dyn TripStore, memory: &'a dyn MemoryStore) -> Self {
        Self { trips, memory }
    }

    pub async fn create_trip(
        &self,
        agent_did: AgentDid,
        title: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Trip, TripServiceError> {
        self.create_trip_with_details(agent_did, title, None, None, None, None, now)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_trip_with_details(
        &self,
        agent_did: AgentDid,
        title: impl Into<String>,
        destination: Option<String>,
        starts_at: Option<DateTime<Utc>>,
        ends_at: Option<DateTime<Utc>>,
        timezone: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<Trip, TripServiceError> {
        let mut trip = Trip::new(agent_did, title, now)?;
        trip.destination = destination.map(|value| value.trim().to_owned());
        trip.starts_at = starts_at;
        trip.ends_at = ends_at;
        trip.timezone = timezone.map(|value| value.trim().to_owned());
        trip.validate()?;
        self.trips.create_trip(trip.clone()).await?;
        Ok(trip)
    }

    pub async fn update_trip(
        &self,
        mut trip: Trip,
        now: DateTime<Utc>,
    ) -> Result<Trip, TripServiceError> {
        trip.updated_at = now;
        trip.validate()?;
        self.trips.update_trip(trip.clone()).await?;
        Ok(trip)
    }

    pub async fn get_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<Trip, TripServiceError> {
        Ok(self.trips.get_trip(agent_did, trip_id).await?)
    }

    pub async fn list_trips(
        &self,
        agent_did: &AgentDid,
        limit: usize,
    ) -> Result<Vec<Trip>, TripServiceError> {
        Ok(self.trips.list_trips(agent_did, limit).await?)
    }

    /// 归档保留行程、子记录和关联记忆；后续写入通过 `ensure_mutable` 拒绝。
    pub async fn archive_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        now: DateTime<Utc>,
    ) -> Result<Trip, TripServiceError> {
        let mut trip = self.trips.get_trip(agent_did, trip_id).await?;
        trip.status = TripStatus::Archived;
        self.update_trip(trip, now).await
    }

    /// 删除行程；适配器在同一事务内删除子记录、事件和关联 trip 作用域记忆。
    pub async fn delete_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<(), TripServiceError> {
        Ok(self.trips.delete_trip(agent_did, trip_id).await?)
    }

    pub async fn save_traveler(
        &self,
        mut traveler: TripTraveler,
        now: DateTime<Utc>,
    ) -> Result<TripTraveler, TripServiceError> {
        self.ensure_mutable(&traveler.agent_did, traveler.trip_id)
            .await?;
        traveler.updated_at = now;
        traveler.validate()?;
        self.trips.upsert_traveler(traveler.clone()).await?;
        Ok(traveler)
    }

    pub async fn list_travelers(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripTraveler>, TripServiceError> {
        self.require_trip(agent_did, trip_id).await?;
        Ok(self.trips.list_travelers(agent_did, trip_id, limit).await?)
    }

    pub async fn save_itinerary_item(
        &self,
        mut item: TripItineraryItem,
        now: DateTime<Utc>,
    ) -> Result<TripItineraryItem, TripServiceError> {
        self.ensure_mutable(&item.agent_did, item.trip_id).await?;
        item.updated_at = now;
        item.validate()?;
        self.trips.upsert_itinerary_item(item.clone()).await?;
        Ok(item)
    }

    pub async fn list_itinerary_items(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripItineraryItem>, TripServiceError> {
        self.require_trip(agent_did, trip_id).await?;
        Ok(self
            .trips
            .list_itinerary_items(agent_did, trip_id, limit)
            .await?)
    }

    pub async fn save_booking(
        &self,
        mut booking: TripBooking,
        now: DateTime<Utc>,
    ) -> Result<TripBooking, TripServiceError> {
        self.ensure_mutable(&booking.agent_did, booking.trip_id)
            .await?;
        booking.updated_at = now;
        booking.validate()?;
        self.trips.upsert_booking(booking.clone()).await?;
        Ok(booking)
    }

    pub async fn list_bookings(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripBooking>, TripServiceError> {
        self.require_trip(agent_did, trip_id).await?;
        Ok(self.trips.list_bookings(agent_did, trip_id, limit).await?)
    }

    pub async fn save_task(
        &self,
        mut task: TripTask,
        now: DateTime<Utc>,
    ) -> Result<TripTask, TripServiceError> {
        self.ensure_mutable(&task.agent_did, task.trip_id).await?;
        task.updated_at = now;
        task.validate()?;
        self.trips.upsert_task(task.clone()).await?;
        Ok(task)
    }

    pub async fn list_tasks(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripTask>, TripServiceError> {
        self.require_trip(agent_did, trip_id).await?;
        Ok(self.trips.list_tasks(agent_did, trip_id, limit).await?)
    }

    pub async fn record_event(&self, event: TripEvent) -> Result<TripEvent, TripServiceError> {
        self.ensure_mutable(&event.agent_did, event.trip_id).await?;
        event.validate()?;
        self.trips.append_event(event.clone()).await?;
        Ok(event)
    }

    pub async fn list_events(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripEvent>, TripServiceError> {
        self.require_trip(agent_did, trip_id).await?;
        Ok(self.trips.list_events(agent_did, trip_id, limit).await?)
    }

    /// 行程写操作统一入口：局部更新、记录查找、归档校验和领域验证都在用例层完成。
    pub async fn apply_operation(
        &self,
        agent_did: AgentDid,
        now: DateTime<Utc>,
        operation: TripOperation,
    ) -> Result<TripOperationResult, TripServiceError> {
        match operation {
            TripOperation::CreateTrip {
                title,
                destination,
                starts_at,
                ends_at,
                timezone,
            } => Ok(TripOperationResult::Trip(
                self.create_trip_with_details(
                    agent_did,
                    title,
                    destination,
                    starts_at,
                    ends_at,
                    timezone,
                    now,
                )
                .await?,
            )),
            TripOperation::UpdateTrip {
                trip_id,
                title,
                destination,
                starts_at,
                ends_at,
                timezone,
                status,
            } => {
                let mut trip = self.get_trip(&agent_did, trip_id).await?;
                if let Some(title) = title {
                    trip.title = title;
                }
                if let Some(destination) = destination {
                    trip.destination = Some(destination);
                }
                if let Some(starts_at) = starts_at {
                    trip.starts_at = Some(starts_at);
                }
                if let Some(ends_at) = ends_at {
                    trip.ends_at = Some(ends_at);
                }
                if let Some(timezone) = timezone {
                    trip.timezone = Some(timezone);
                }
                if let Some(status) = status {
                    trip.status = status;
                }
                Ok(TripOperationResult::Trip(
                    self.update_trip(trip, now).await?,
                ))
            }
            TripOperation::SaveTraveler {
                trip_id,
                traveler_id,
                name,
                relationship,
                notes,
            } => {
                let mut traveler = match traveler_id {
                    Some(traveler_id) => {
                        self.find_traveler(&agent_did, trip_id, traveler_id).await?
                    }
                    None => {
                        let name = name
                            .clone()
                            .ok_or(TripValidationError::EmptyField("traveler name"))?;
                        TripTraveler::new(agent_did.clone(), trip_id, name, now)?
                    }
                };
                if let Some(name) = name {
                    if traveler_id.is_some() {
                        traveler.name = name;
                    }
                }
                if let Some(relationship) = relationship {
                    traveler.relationship = Some(relationship);
                }
                if let Some(notes) = notes {
                    traveler.notes = Some(notes);
                }
                Ok(TripOperationResult::Traveler(
                    self.save_traveler(traveler, now).await?,
                ))
            }
            TripOperation::SaveItineraryItem {
                trip_id,
                item_id,
                title,
                starts_at,
                ends_at,
                location,
                notes,
                status,
                position,
            } => {
                let mut item = match item_id {
                    Some(item_id) => {
                        self.find_itinerary_item(&agent_did, trip_id, item_id)
                            .await?
                    }
                    None => {
                        let title = title
                            .clone()
                            .ok_or(TripValidationError::EmptyField("itinerary title"))?;
                        TripItineraryItem::new(
                            agent_did.clone(),
                            trip_id,
                            title,
                            position.unwrap_or(0),
                            now,
                        )?
                    }
                };
                if let Some(title) = title {
                    if item_id.is_some() {
                        item.title = title;
                    }
                }
                if let Some(starts_at) = starts_at {
                    item.starts_at = Some(starts_at);
                }
                if let Some(ends_at) = ends_at {
                    item.ends_at = Some(ends_at);
                }
                if let Some(location) = location {
                    item.location = Some(location);
                }
                if let Some(notes) = notes {
                    item.notes = Some(notes);
                }
                if let Some(status) = status {
                    item.status = status;
                }
                if let Some(position) = position {
                    if item_id.is_some() {
                        item.position = position;
                    }
                }
                Ok(TripOperationResult::ItineraryItem(
                    self.save_itinerary_item(item, now).await?,
                ))
            }
            TripOperation::SaveBooking {
                trip_id,
                booking_id,
                kind,
                title,
                provider,
                confirmation_ref,
                currency,
                starts_at,
                ends_at,
                notes,
                status,
            } => {
                let mut booking = match booking_id {
                    Some(booking_id) => self.find_booking(&agent_did, trip_id, booking_id).await?,
                    None => {
                        let kind = kind.ok_or(TripValidationError::EmptyField("booking kind"))?;
                        let title = title
                            .clone()
                            .ok_or(TripValidationError::EmptyField("booking title"))?;
                        TripBooking::new(agent_did.clone(), trip_id, kind, title, now)?
                    }
                };
                if let Some(kind) = kind {
                    if booking_id.is_some() {
                        booking.kind = kind;
                    }
                }
                if let Some(title) = title {
                    if booking_id.is_some() {
                        booking.title = title;
                    }
                }
                if let Some(provider) = provider {
                    booking.provider = Some(provider);
                }
                if let Some(confirmation_ref) = confirmation_ref {
                    booking.confirmation_ref = Some(confirmation_ref);
                }
                if let Some(currency) = currency {
                    booking.currency = Some(currency);
                }
                if let Some(starts_at) = starts_at {
                    booking.starts_at = Some(starts_at);
                }
                if let Some(ends_at) = ends_at {
                    booking.ends_at = Some(ends_at);
                }
                if let Some(notes) = notes {
                    booking.notes = Some(notes);
                }
                if let Some(status) = status {
                    booking.status = status;
                }
                Ok(TripOperationResult::Booking(
                    self.save_booking(booking, now).await?,
                ))
            }
            TripOperation::SaveTask {
                trip_id,
                task_id,
                title,
                due_at,
                notes,
                status,
            } => {
                let mut task = match task_id {
                    Some(task_id) => self.find_task(&agent_did, trip_id, task_id).await?,
                    None => {
                        let title = title
                            .clone()
                            .ok_or(TripValidationError::EmptyField("task title"))?;
                        TripTask::new(agent_did.clone(), trip_id, title, now)?
                    }
                };
                if let Some(title) = title {
                    if task_id.is_some() {
                        task.title = title;
                    }
                }
                if let Some(due_at) = due_at {
                    task.due_at = Some(due_at);
                }
                if let Some(notes) = notes {
                    task.notes = Some(notes);
                }
                if let Some(status) = status {
                    task.status = status;
                }
                Ok(TripOperationResult::Task(self.save_task(task, now).await?))
            }
            TripOperation::AppendEvent {
                trip_id,
                kind,
                summary,
                record_id,
            } => {
                let payload = match record_id {
                    Some(record_id) => {
                        serde_json::json!({ "summary": summary, "record_id": record_id.to_string() })
                    }
                    None => serde_json::json!({ "summary": summary }),
                };
                let event = TripEvent::new(agent_did, trip_id, kind, payload, now)?;
                Ok(TripOperationResult::Event(self.record_event(event).await?))
            }
        }
    }

    /// 记忆工具写入 trip 作用域前验证行程存在且可变；模型工具不再重复实现归档判断。
    pub async fn validate_memory_access(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        require_mutable: bool,
    ) -> Result<(), TripServiceError> {
        let trip = self.require_trip(agent_did, trip_id).await?;
        if require_mutable && trip.status == TripStatus::Archived {
            return Err(TripServiceError::TripArchived);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn capture_trip_memory(
        &self,
        agent_did: AgentDid,
        trip_id: TripId,
        kind: MemoryKind,
        content: String,
        provenance: MemoryProvenance,
        source_ref: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<MemoryItem, TripServiceError> {
        self.ensure_mutable(&agent_did, trip_id).await?;
        let scope_id = Uuid::from(trip_id).to_string();
        Ok(MemoryService::new(self.memory)
            .capture(
                MemoryDraft::new(agent_did, kind, content, provenance, now)
                    .with_scope(MemoryScopeKind::Trip, Some(scope_id))
                    .with_source_ref(source_ref),
            )
            .await?)
    }

    pub async fn list_trip_memories(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        status: MemoryStatus,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, TripServiceError> {
        self.require_trip(agent_did, trip_id).await?;
        let scope_id = Uuid::from(trip_id).to_string();
        Ok(MemoryService::new(self.memory)
            .list_scope(
                agent_did,
                MemoryScopeKind::Trip,
                Some(&scope_id),
                status,
                limit,
            )
            .await?)
    }

    async fn find_traveler(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        traveler_id: TripTravelerId,
    ) -> Result<TripTraveler, TripServiceError> {
        self.list_travelers(agent_did, trip_id, MAX_TRIP_LIST_LIMIT)
            .await?
            .into_iter()
            .find(|traveler| traveler.traveler_id == traveler_id)
            .ok_or(TripServiceError::RecordNotFound)
    }

    async fn find_itinerary_item(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        item_id: TripItineraryItemId,
    ) -> Result<TripItineraryItem, TripServiceError> {
        self.list_itinerary_items(agent_did, trip_id, MAX_TRIP_LIST_LIMIT)
            .await?
            .into_iter()
            .find(|item| item.itinerary_item_id == item_id)
            .ok_or(TripServiceError::RecordNotFound)
    }

    async fn find_booking(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        booking_id: TripBookingId,
    ) -> Result<TripBooking, TripServiceError> {
        self.list_bookings(agent_did, trip_id, MAX_TRIP_LIST_LIMIT)
            .await?
            .into_iter()
            .find(|booking| booking.booking_id == booking_id)
            .ok_or(TripServiceError::RecordNotFound)
    }

    async fn find_task(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        task_id: TripTaskId,
    ) -> Result<TripTask, TripServiceError> {
        self.list_tasks(agent_did, trip_id, MAX_TRIP_LIST_LIMIT)
            .await?
            .into_iter()
            .find(|task| task.task_id == task_id)
            .ok_or(TripServiceError::RecordNotFound)
    }

    async fn require_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<Trip, TripServiceError> {
        Ok(self.trips.get_trip(agent_did, trip_id).await?)
    }

    async fn ensure_mutable(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<Trip, TripServiceError> {
        let trip = self.require_trip(agent_did, trip_id).await?;
        if trip.status == TripStatus::Archived {
            return Err(TripServiceError::TripArchived);
        }
        Ok(trip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_trip_operation_matches_ui_json_contract() {
        let trip_id = TripId::from(Uuid::now_v7());
        let task_id = TripTaskId::from(Uuid::now_v7());
        let save_task: TripOperation = serde_json::from_value(serde_json::json!({
            "operation": "save_task",
            "trip_id": trip_id.to_string(),
            "record_id": task_id.to_string(),
            "status": "done"
        }))
        .unwrap();
        match save_task {
            TripOperation::SaveTask {
                trip_id: parsed_trip_id,
                task_id: Some(parsed_task_id),
                status: Some(TripTaskStatus::Done),
                title: None,
                due_at: None,
                notes: None,
            } => {
                assert_eq!(parsed_trip_id, trip_id);
                assert_eq!(parsed_task_id, task_id);
            }
            other => panic!("unexpected operation: {other:?}"),
        }
        let update: TripOperation = serde_json::from_value(serde_json::json!({
            "operation": "update_trip",
            "trip_id": trip_id.to_string(),
            "title": "Osaka"
        }))
        .unwrap();
        match update {
            TripOperation::UpdateTrip {
                trip_id: parsed_trip_id,
                title: Some(title),
                destination: None,
                starts_at: None,
                ends_at: None,
                timezone: None,
                status: None,
            } => {
                assert_eq!(parsed_trip_id, trip_id);
                assert_eq!(title, "Osaka");
            }
            other => panic!("unexpected operation: {other:?}"),
        }
        assert!(serde_json::from_value::<TripOperation>(
            serde_json::json!({"operation": "unknown"})
        )
        .is_err());
        let create = TripOperation::CreateTrip {
            title: "Kyoto".to_owned(),
            destination: None,
            starts_at: None,
            ends_at: None,
            timezone: None,
        };
        let encoded = serde_json::to_value(&create).unwrap();
        assert_eq!(encoded["operation"], "create_trip");
        assert_eq!(encoded["title"], "Kyoto");
    }
}
