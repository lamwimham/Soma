use agent_core::identity::AgentDid;
use agent_core::memory::{
    MemoryItem, MemoryKind, MemoryProvenance, MemoryScopeKind, MemoryStatus, MemoryStore,
};
use agent_core::trip::{
    Trip, TripBooking, TripEvent, TripId, TripItineraryItem, TripStatus, TripStore, TripTask,
    TripTraveler, TripValidationError,
};
use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;

use crate::memory::{MemoryService, MemoryServiceError};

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
            .capture_scoped(
                agent_did,
                MemoryScopeKind::Trip,
                Some(scope_id),
                kind,
                content,
                provenance,
                source_ref,
                now,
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
