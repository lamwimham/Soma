use agent_core::identity::AgentDid;
use agent_core::trip::{
    Trip, TripBooking, TripBookingKind, TripEvent, TripEventKind, TripItineraryItem, TripTask,
    TripTraveler, TripValidationError, MAX_TRIP_EVENT_PAYLOAD_BYTES, MAX_TRIP_TITLE_BYTES,
};
use chrono::{TimeDelta, TimeZone, Utc};
use serde_json::json;

fn did(value: &str) -> AgentDid {
    AgentDid::try_from(value.to_owned()).unwrap()
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 30, 8, 0, 0).unwrap()
}

fn assert_round_trip<T>(value: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug + Clone,
{
    let encoded = serde_json::to_value(value).unwrap();
    let decoded: T = serde_json::from_value(encoded).unwrap();
    assert_eq!(&decoded, value);
}

#[test]
fn trip_entities_round_trip_json_with_stable_defaults() {
    let agent = did("did:web:agent.example");
    let mut trip = Trip::new(agent.clone(), "  Tokyo spring trip  ", now()).unwrap();
    assert_eq!(trip.title, "Tokyo spring trip");
    assert_eq!(trip.status.as_str(), "planning");
    trip.destination = Some("Tokyo".to_owned());
    trip.starts_at = Some(now() + TimeDelta::days(1));
    trip.ends_at = Some(now() + TimeDelta::days(4));
    trip.timezone = Some("Asia/Tokyo".to_owned());
    trip.validate().unwrap();

    let traveler = TripTraveler::new(agent.clone(), trip.trip_id, "Alex", now()).unwrap();
    let mut item =
        TripItineraryItem::new(agent.clone(), trip.trip_id, "Shibuya walk", 1, now()).unwrap();
    item.starts_at = Some(now() + TimeDelta::hours(2));
    item.ends_at = Some(now() + TimeDelta::hours(4));
    item.status = agent_core::trip::TripItineraryItemStatus::Confirmed;
    item.validate().unwrap();
    let booking = TripBooking::new(
        agent.clone(),
        trip.trip_id,
        TripBookingKind::Flight,
        "NH 106",
        now(),
    )
    .unwrap();
    let task = TripTask::new(agent.clone(), trip.trip_id, "Buy JR pass", now()).unwrap();
    let event = TripEvent::new(
        agent,
        trip.trip_id,
        TripEventKind::ItineraryUpdated,
        json!({"item_id": item.itinerary_item_id, "action": "added"}),
        now(),
    )
    .unwrap();

    assert_round_trip(&trip);
    assert_round_trip(&traveler);
    assert_round_trip(&item);
    assert_round_trip(&booking);
    assert_round_trip(&task);
    assert_round_trip(&event);
    assert_eq!(serde_json::to_value(&trip).unwrap()["status"], "planning");
    assert_eq!(serde_json::to_value(&booking).unwrap()["kind"], "flight");
}

#[test]
fn rejects_invalid_trip_fields_ranges_and_event_payloads() {
    let agent = did("did:web:agent.example");
    assert_eq!(
        Trip::new(agent.clone(), "  ", now()).unwrap_err(),
        TripValidationError::EmptyField("trip title")
    );
    assert_eq!(
        Trip::new(agent.clone(), "x".repeat(MAX_TRIP_TITLE_BYTES + 1), now()).unwrap_err(),
        TripValidationError::TooLong("trip title")
    );
    assert_eq!(
        Trip::new(agent.clone(), "line\nbreak", now()).unwrap_err(),
        TripValidationError::ControlCharacters("trip title")
    );

    let mut trip = Trip::new(agent.clone(), "Kyoto", now()).unwrap();
    trip.starts_at = Some(now() + TimeDelta::days(2));
    trip.ends_at = Some(now() + TimeDelta::days(1));
    assert_eq!(trip.validate(), Err(TripValidationError::InvalidTimeRange));
    trip.starts_at = None;
    assert_eq!(trip.validate(), Err(TripValidationError::InvalidTimeRange));

    let mut traveler = TripTraveler::new(agent.clone(), trip.trip_id, "Sam", now()).unwrap();
    traveler.notes = Some("Line one\nLine two".to_owned());
    traveler.validate().unwrap();
    traveler.relationship = Some(" ".to_owned());
    assert_eq!(
        traveler.validate(),
        Err(TripValidationError::EmptyField("traveler relationship"))
    );

    let booking = TripBooking::new(
        agent.clone(),
        trip.trip_id,
        TripBookingKind::Lodging,
        "Hotel",
        now(),
    )
    .unwrap();
    let mut bad_booking = booking.clone();
    bad_booking.ends_at = Some(now());
    assert_eq!(
        bad_booking.validate(),
        Err(TripValidationError::InvalidTimeRange)
    );

    assert_eq!(
        TripEvent::new(
            agent.clone(),
            trip.trip_id,
            TripEventKind::Note,
            json!(["not", "object"]),
            now()
        )
        .unwrap_err(),
        TripValidationError::InvalidEventPayload
    );
    assert_eq!(
        TripEvent::new(
            agent,
            trip.trip_id,
            TripEventKind::Note,
            json!({"text": "x".repeat(MAX_TRIP_EVENT_PAYLOAD_BYTES + 1)}),
            now()
        )
        .unwrap_err(),
        TripValidationError::InvalidEventPayload
    );
}
