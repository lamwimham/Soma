use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::identity::AgentDid;

pub const MAX_TRIP_LIST_LIMIT: usize = 500;
pub const MAX_TRIP_TITLE_BYTES: usize = 200;
pub const MAX_TRIP_SHORT_BYTES: usize = 200;
pub const MAX_TRIP_NOTES_BYTES: usize = 2000;
pub const MAX_TRIP_EVENT_PAYLOAD_BYTES: usize = 8192;
pub const MAX_TRIP_EVENT_SUMMARY_BYTES: usize = 1000;
pub const MAX_TRIP_POSITION: u32 = 100_000;

macro_rules! trip_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl From<$name> for Uuid {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(formatter)
            }
        }
    };
}

trip_id!(TripId);
trip_id!(TripTravelerId);
trip_id!(TripItineraryItemId);
trip_id!(TripBookingId);
trip_id!(TripTaskId);
trip_id!(TripEventId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripStatus {
    Planning,
    Active,
    Completed,
    Archived,
}

impl TripStatus {
    pub const ALL: [Self; 4] = [
        Self::Planning,
        Self::Active,
        Self::Completed,
        Self::Archived,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Archived => "archived",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "planning" => Self::Planning,
            "active" => Self::Active,
            "completed" => Self::Completed,
            "archived" => Self::Archived,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripItineraryItemStatus {
    Planned,
    Confirmed,
    Cancelled,
}

impl TripItineraryItemStatus {
    pub const ALL: [Self; 3] = [Self::Planned, Self::Confirmed, Self::Cancelled];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Confirmed => "confirmed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripBookingKind {
    Flight,
    Lodging,
    Train,
    Car,
    Activity,
    Other,
}

impl TripBookingKind {
    pub const ALL: [Self; 6] = [
        Self::Flight,
        Self::Lodging,
        Self::Train,
        Self::Car,
        Self::Activity,
        Self::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flight => "flight",
            Self::Lodging => "lodging",
            Self::Train => "train",
            Self::Car => "car",
            Self::Activity => "activity",
            Self::Other => "other",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "flight" => Self::Flight,
            "lodging" => Self::Lodging,
            "train" => Self::Train,
            "car" => Self::Car,
            "activity" => Self::Activity,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripBookingStatus {
    Planned,
    Confirmed,
    Cancelled,
}

impl TripBookingStatus {
    pub const ALL: [Self; 3] = [Self::Planned, Self::Confirmed, Self::Cancelled];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Confirmed => "confirmed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripTaskStatus {
    Open,
    Done,
    Cancelled,
}

impl TripTaskStatus {
    pub const ALL: [Self; 3] = [Self::Open, Self::Done, Self::Cancelled];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TripEventKind {
    TripCreated,
    TripUpdated,
    TravelerUpdated,
    ItineraryUpdated,
    BookingUpdated,
    TaskUpdated,
    Note,
}

impl TripEventKind {
    pub const ALL: [Self; 7] = [
        Self::TripCreated,
        Self::TripUpdated,
        Self::TravelerUpdated,
        Self::ItineraryUpdated,
        Self::BookingUpdated,
        Self::TaskUpdated,
        Self::Note,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TripCreated => "trip_created",
            Self::TripUpdated => "trip_updated",
            Self::TravelerUpdated => "traveler_updated",
            Self::ItineraryUpdated => "itinerary_updated",
            Self::BookingUpdated => "booking_updated",
            Self::TaskUpdated => "task_updated",
            Self::Note => "note",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TripValidationError {
    #[error("{0} cannot be empty")]
    EmptyField(&'static str),
    #[error("{0} exceeds the maximum length")]
    TooLong(&'static str),
    #[error("{0} contains control characters")]
    ControlCharacters(&'static str),
    #[error("trip time range is invalid")]
    InvalidTimeRange,
    #[error("trip timezone is not a valid IANA-style identifier")]
    InvalidTimezone,
    #[error("trip currency must be a three-letter uppercase code")]
    InvalidCurrency,
    #[error("booking confirmation reference is invalid")]
    InvalidReference,
    #[error("trip event payload must be a bounded JSON object")]
    InvalidEventPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trip {
    pub trip_id: TripId,
    pub agent_did: AgentDid,
    pub title: String,
    pub destination: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub timezone: Option<String>,
    pub status: TripStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Trip {
    pub fn new(
        agent_did: AgentDid,
        title: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, TripValidationError> {
        let trip = Self {
            trip_id: TripId::new(),
            agent_did,
            title: title.into().trim().to_owned(),
            destination: None,
            starts_at: None,
            ends_at: None,
            timezone: None,
            status: TripStatus::Planning,
            created_at: now,
            updated_at: now,
        };
        trip.validate()?;
        Ok(trip)
    }

    pub fn validate(&self) -> Result<(), TripValidationError> {
        validate_required("trip title", &self.title, MAX_TRIP_TITLE_BYTES, false)?;
        validate_optional(
            "trip destination",
            &self.destination,
            MAX_TRIP_TITLE_BYTES,
            false,
        )?;
        if let Some(timezone) = &self.timezone {
            validate_trip_timezone(timezone)?;
        }
        validate_trip_time_range(self.starts_at, self.ends_at, true)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TripTraveler {
    pub traveler_id: TripTravelerId,
    pub agent_did: AgentDid,
    pub trip_id: TripId,
    pub name: String,
    pub relationship: Option<String>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl TripTraveler {
    pub fn new(
        agent_did: AgentDid,
        trip_id: TripId,
        name: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, TripValidationError> {
        let traveler = Self {
            traveler_id: TripTravelerId::new(),
            agent_did,
            trip_id,
            name: name.into().trim().to_owned(),
            relationship: None,
            notes: None,
            created_at: now,
            updated_at: now,
        };
        traveler.validate()?;
        Ok(traveler)
    }

    pub fn validate(&self) -> Result<(), TripValidationError> {
        validate_required("traveler name", &self.name, MAX_TRIP_TITLE_BYTES, false)?;
        validate_optional(
            "traveler relationship",
            &self.relationship,
            MAX_TRIP_SHORT_BYTES,
            false,
        )?;
        validate_optional("traveler notes", &self.notes, MAX_TRIP_NOTES_BYTES, true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TripItineraryItem {
    pub itinerary_item_id: TripItineraryItemId,
    pub agent_did: AgentDid,
    pub trip_id: TripId,
    pub title: String,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub location: Option<String>,
    pub notes: Option<String>,
    pub status: TripItineraryItemStatus,
    pub position: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl TripItineraryItem {
    pub fn new(
        agent_did: AgentDid,
        trip_id: TripId,
        title: impl Into<String>,
        position: u32,
        now: DateTime<Utc>,
    ) -> Result<Self, TripValidationError> {
        let item = Self {
            itinerary_item_id: TripItineraryItemId::new(),
            agent_did,
            trip_id,
            title: title.into().trim().to_owned(),
            starts_at: None,
            ends_at: None,
            location: None,
            notes: None,
            status: TripItineraryItemStatus::Planned,
            position,
            created_at: now,
            updated_at: now,
        };
        item.validate()?;
        Ok(item)
    }

    pub fn validate(&self) -> Result<(), TripValidationError> {
        validate_required("itinerary title", &self.title, MAX_TRIP_TITLE_BYTES, false)?;
        validate_optional(
            "itinerary location",
            &self.location,
            MAX_TRIP_TITLE_BYTES,
            false,
        )?;
        validate_optional("itinerary notes", &self.notes, MAX_TRIP_NOTES_BYTES, true)?;
        validate_trip_time_range(self.starts_at, self.ends_at, true)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TripBooking {
    pub booking_id: TripBookingId,
    pub agent_did: AgentDid,
    pub trip_id: TripId,
    pub kind: TripBookingKind,
    pub title: String,
    pub provider: Option<String>,
    pub confirmation_ref: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub notes: Option<String>,
    pub status: TripBookingStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl TripBooking {
    pub fn new(
        agent_did: AgentDid,
        trip_id: TripId,
        kind: TripBookingKind,
        title: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, TripValidationError> {
        let booking = Self {
            booking_id: TripBookingId::new(),
            agent_did,
            trip_id,
            kind,
            title: title.into().trim().to_owned(),
            provider: None,
            confirmation_ref: None,
            currency: None,
            starts_at: None,
            ends_at: None,
            notes: None,
            status: TripBookingStatus::Planned,
            created_at: now,
            updated_at: now,
        };
        booking.validate()?;
        Ok(booking)
    }

    pub fn validate(&self) -> Result<(), TripValidationError> {
        validate_required("booking title", &self.title, MAX_TRIP_TITLE_BYTES, false)?;
        validate_optional(
            "booking provider",
            &self.provider,
            MAX_TRIP_TITLE_BYTES,
            false,
        )?;
        if let Some(reference) = &self.confirmation_ref {
            validate_trip_booking_reference(reference)?;
        }
        if let Some(currency) = &self.currency {
            validate_trip_currency(currency)?;
        }
        validate_optional("booking notes", &self.notes, MAX_TRIP_NOTES_BYTES, true)?;
        validate_trip_time_range(self.starts_at, self.ends_at, true)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TripTask {
    pub task_id: TripTaskId,
    pub agent_did: AgentDid,
    pub trip_id: TripId,
    pub title: String,
    pub due_at: Option<DateTime<Utc>>,
    pub notes: Option<String>,
    pub status: TripTaskStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl TripTask {
    pub fn new(
        agent_did: AgentDid,
        trip_id: TripId,
        title: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<Self, TripValidationError> {
        let task = Self {
            task_id: TripTaskId::new(),
            agent_did,
            trip_id,
            title: title.into().trim().to_owned(),
            due_at: None,
            notes: None,
            status: TripTaskStatus::Open,
            created_at: now,
            updated_at: now,
        };
        task.validate()?;
        Ok(task)
    }

    pub fn validate(&self) -> Result<(), TripValidationError> {
        validate_required("task title", &self.title, MAX_TRIP_TITLE_BYTES, false)?;
        validate_optional("task notes", &self.notes, MAX_TRIP_NOTES_BYTES, true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TripEvent {
    pub event_id: TripEventId,
    pub agent_did: AgentDid,
    pub trip_id: TripId,
    pub kind: TripEventKind,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

impl TripEvent {
    pub fn new(
        agent_did: AgentDid,
        trip_id: TripId,
        kind: TripEventKind,
        payload: Value,
        now: DateTime<Utc>,
    ) -> Result<Self, TripValidationError> {
        let event = Self {
            event_id: TripEventId::new(),
            agent_did,
            trip_id,
            kind,
            payload,
            created_at: now,
        };
        event.validate()?;
        Ok(event)
    }

    pub fn validate(&self) -> Result<(), TripValidationError> {
        if !self.payload.is_object() {
            return Err(TripValidationError::InvalidEventPayload);
        }
        if self
            .payload
            .get("summary")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|summary| summary.len() > MAX_TRIP_EVENT_SUMMARY_BYTES)
        {
            return Err(TripValidationError::InvalidEventPayload);
        }
        let encoded = serde_json::to_vec(&self.payload)
            .map_err(|_| TripValidationError::InvalidEventPayload)?;
        if encoded.len() > MAX_TRIP_EVENT_PAYLOAD_BYTES {
            return Err(TripValidationError::InvalidEventPayload);
        }
        Ok(())
    }
}

/// 校验 IANA 风格时区标识（如 Asia/Tokyo、UTC、Etc/GMT+8），不进行网络或时区库查询。
pub fn validate_trip_timezone(value: &str) -> Result<(), TripValidationError> {
    if value != value.trim()
        || value.is_empty()
        || value.len() > MAX_TRIP_SHORT_BYTES
        || value.chars().count() > MAX_TRIP_SHORT_BYTES
    {
        return Err(TripValidationError::InvalidTimezone);
    }
    let segments = value.split('/').collect::<Vec<_>>();
    if segments.is_empty() || segments.len() > 3 {
        return Err(TripValidationError::InvalidTimezone);
    }
    let valid = segments.iter().all(|segment| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'+'))
    }) && segments[0]
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic());
    if valid {
        Ok(())
    } else {
        Err(TripValidationError::InvalidTimezone)
    }
}

/// 校验 ISO 4217 风格的字母货币代码（例如 USD、CNY）。
pub fn validate_trip_currency(value: &str) -> Result<(), TripValidationError> {
    if value.len() == 3 && value.bytes().all(|byte| byte.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(TripValidationError::InvalidCurrency)
    }
}

/// 校验预订确认号：单行、长度受限，仅允许常见可打印 ASCII 字符。
pub fn validate_trip_booking_reference(value: &str) -> Result<(), TripValidationError> {
    if value != value.trim()
        || value.is_empty()
        || value.len() > MAX_TRIP_SHORT_BYTES
        || value.chars().any(|character| {
            character.is_control()
                || !(character.is_ascii_alphanumeric()
                    || matches!(character, ' ' | '-' | '_' | '.' | '/' | '+'))
        })
    {
        return Err(TripValidationError::InvalidReference);
    }
    Ok(())
}

/// 供工具/输入端复用的文本校验，避免在 host 再复制长度与控制字符规则。
pub fn validate_trip_input_text(
    value: &str,
    max_bytes: usize,
    multiline: bool,
) -> Result<(), TripValidationError> {
    validate_required("trip field", value, max_bytes, multiline)
}

/// 统一的行程时间范围校验：结束时间必须有开始时间（按场景要求）且严格晚于开始。
pub fn validate_trip_time_range(
    starts_at: Option<DateTime<Utc>>,
    ends_at: Option<DateTime<Utc>>,
    require_start: bool,
) -> Result<(), TripValidationError> {
    match (starts_at, ends_at) {
        (Some(starts_at), Some(ends_at)) if starts_at >= ends_at => {
            Err(TripValidationError::InvalidTimeRange)
        }
        (None, Some(_)) if require_start => Err(TripValidationError::InvalidTimeRange),
        _ => Ok(()),
    }
}

fn validate_required(
    field: &'static str,
    value: &str,
    max_bytes: usize,
    multiline: bool,
) -> Result<(), TripValidationError> {
    if value.trim().is_empty() {
        return Err(TripValidationError::EmptyField(field));
    }
    if value.len() > max_bytes {
        return Err(TripValidationError::TooLong(field));
    }
    if has_disallowed_control(value, multiline) {
        return Err(TripValidationError::ControlCharacters(field));
    }
    Ok(())
}

fn validate_optional(
    field: &'static str,
    value: &Option<String>,
    max_bytes: usize,
    multiline: bool,
) -> Result<(), TripValidationError> {
    if let Some(value) = value {
        validate_required(field, value, max_bytes, multiline)?;
    }
    Ok(())
}

fn has_disallowed_control(value: &str, multiline: bool) -> bool {
    value.chars().any(|character| {
        character.is_control() && !(multiline && matches!(character, '\n' | '\r' | '\t'))
    })
}

#[derive(Debug, Error)]
pub enum TripStoreError {
    #[error(transparent)]
    Invalid(#[from] TripValidationError),
    #[error("trip was not found")]
    NotFound,
    #[error("trip already exists")]
    AlreadyExists,
    #[error("trip list limit must be between 1 and {MAX_TRIP_LIST_LIMIT}")]
    InvalidLimit,
    #[error("trip storage is unavailable: {0}")]
    Storage(String),
}

/// 行程聚合及其子记录都按 agent_did 隔离；写入前适配器必须验证 trip 属于同一 Agent。
#[async_trait]
pub trait TripStore: Send + Sync {
    async fn create_trip(&self, trip: Trip) -> Result<(), TripStoreError>;
    async fn update_trip(&self, trip: Trip) -> Result<(), TripStoreError>;
    async fn get_trip(&self, agent_did: &AgentDid, trip_id: TripId)
        -> Result<Trip, TripStoreError>;
    async fn list_trips(
        &self,
        agent_did: &AgentDid,
        limit: usize,
    ) -> Result<Vec<Trip>, TripStoreError>;
    /// 删除行程、其子记录/事件，以及同一 Agent 下 scope_id 指向该行程的 trip 作用域记忆。
    async fn delete_trip(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
    ) -> Result<(), TripStoreError>;

    async fn upsert_traveler(&self, traveler: TripTraveler) -> Result<(), TripStoreError>;
    async fn list_travelers(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripTraveler>, TripStoreError>;

    async fn upsert_itinerary_item(&self, item: TripItineraryItem) -> Result<(), TripStoreError>;
    async fn list_itinerary_items(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripItineraryItem>, TripStoreError>;

    async fn upsert_booking(&self, booking: TripBooking) -> Result<(), TripStoreError>;
    async fn list_bookings(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripBooking>, TripStoreError>;

    async fn upsert_task(&self, task: TripTask) -> Result<(), TripStoreError>;
    async fn list_tasks(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripTask>, TripStoreError>;

    async fn append_event(&self, event: TripEvent) -> Result<(), TripStoreError>;
    /// 返回最近追加的事件（序号倒序），用于行程最近动态。
    async fn list_events(
        &self,
        agent_did: &AgentDid,
        trip_id: TripId,
        limit: usize,
    ) -> Result<Vec<TripEvent>, TripStoreError>;
}
