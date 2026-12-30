# Trip Dossier contract

Trip Dossier is the structured long-term memory layer for travel planning and in-trip management
(issue #275, Phase 2.1). It stores changing trip state separately from prose memory entries while
keeping both under the same `agent_did` boundary and local SQLite database.

## Domain model

`agent-core::trip` owns the portable types, validation, IDs, and the `TripStore` port. All IDs are
UUIDv7 newtypes; timestamps are UTC.

| Entity | Purpose | Key fields |
| --- | --- | --- |
| `Trip` | Trip container | `trip_id`, `title`, `destination?`, `starts_at?`, `ends_at?`, `timezone?`, `status` (`planning`/`active`/`completed`/`archived`), timestamps |
| `TripTraveler` | Traveler on a trip | `traveler_id`, `name`, `relationship?`, `notes?` |
| `TripItineraryItem` | Ordered itinerary entry | `itinerary_item_id`, `title`, `starts_at?`, `ends_at?`, `location?`, `notes?`, `status` (`planned`/`confirmed`/`cancelled`), `position` |
| `TripBooking` | Flight/lodging/train/car/activity booking | `booking_id`, `kind`, `title`, `provider?`, `confirmation_ref?`, `starts_at?`, `ends_at?`, `notes?`, `status` |
| `TripTask` | Pre-trip or in-trip todo | `task_id`, `title`, `due_at?`, `notes?`, `status` (`open`/`done`/`cancelled`) |
| `TripEvent` | Append-only trip activity record | `event_id`, `kind`, bounded JSON object `payload`, `created_at` |

Validation rejects empty or oversized required text, control characters in single-line fields,
invalid time ranges (an end time requires a start time and must be later), and non-object or
oversized event payloads. Optional notes allow line breaks. Booking confirmation references are
stored as data and must not contain credentials or secrets.

## Persistence and migration

Schema v10 is additive and adds `trips`, `trip_travelers`, `trip_itinerary_items`,
`trip_bookings`, `trip_tasks`, and `trip_events`. Every table leads with `agent_did`; child and
event rows reference `(agent_did, trip_id)` with `ON DELETE CASCADE`. Stored JSON records preserve
the portable domain shape while indexed columns (`updated_*`, `starts_at`, `position`, `due_at`,
`seq`) provide deterministic ordering:

- Trips: most recently updated first, then `trip_id`.
- Travelers: name, then `traveler_id`.
- Itinerary items: timed items by `starts_at`, then `position`, then id; untimed items last.
- Bookings: timed items by `starts_at`, then id; untimed last.
- Tasks: due items by `due_at`, then id; undated last.
- Events: most recently appended first (`seq DESC`).

The v9→v10 migration creates these tables without touching existing conversation, memory, or FTS
data. Legacy databases continue to open through the normal migration path.

## Application service

`agent-app::trip::TripService` coordinates the trip and memory ports:

- `create_trip`, `update_trip`, `get_trip`, `list_trips`, `archive_trip`, and `delete_trip`.
- `save_*`/`list_*` use cases for travelers, itinerary items, bookings, tasks; updates replace the
  entity by ID while preserving its `created_at`.
- `record_event` validates and appends an event; `list_events` returns recent events first.
- All child/memory writes require the trip to exist for the same `agent_did`. Archived trips are
  read-only: metadata reads, lists, and event history remain available, while child saves and new
  trip memories return `TripArchived`. `update_trip` remains available for explicit status changes.

## Trip-scoped memory integration

Trip-scoped memories use the existing entry model with `scope_kind = trip` and
`scope_id = <trip UUID string>`. `MemoryService::capture_scoped` and `list_scope` validate that
non-global scopes carry a non-empty id and that global scope has none; the SQLite adapter adds
`MemoryStore::list_in_scope` with the same `agent_did` + scope + status + limit filtering and
recency ordering as normal lists.

`TripService::capture_trip_memory` requires an existing non-archived trip before writing, and
`list_trip_memories` requires the trip to exist for the active agent (so another agent or a
deleted trip returns not found instead of orphaned data).

Lifecycle rules:

- **Archive** preserves the trip, its child records/events, and linked trip-scoped memories;
  archived trips reject new child/memory writes. Linked memories keep their existing lifecycle
  state and remain inspectable through scope listing.
- **Delete** runs in one SQLite transaction: it removes the trip, child records and events via
  cascade, and all `memory_items` rows for the same `agent_did` whose `scope_kind = trip` and
  `scope_id` matches the deleted trip. FTS triggers clean up the index in the same transaction.
  Trip-scoped memories belonging to another agent with the same raw `scope_id` are untouched.
- Global memories and memories for other trips are never affected by trip deletion.

## Deferred follow-ups

Model-facing trip tools, active-trip runtime context, and the Trip Dossier desktop UI are tracked
separately under the **Memory System** milestone. Automatic extraction/consolidation, semantic
retrieval, and multi-device sync remain later phases.
