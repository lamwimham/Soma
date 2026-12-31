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
| `TripBooking` | Flight/lodging/train/car/activity booking | `booking_id`, `kind`, `title`, `provider?`, `confirmation_ref?`, `currency?`, `starts_at?`, `ends_at?`, `notes?`, `status` |
| `TripTask` | Pre-trip or in-trip todo | `task_id`, `title`, `due_at?`, `notes?`, `status` (`open`/`done`/`cancelled`) |
| `TripEvent` | Append-only trip activity record | `event_id`, `kind`, bounded JSON object `payload`, `created_at` |

Validation rejects empty or oversized required text, control characters in single-line fields,
invalid time ranges (an end time requires a start time and must be later), and non-object or
oversized event payloads. Optional notes allow line breaks. Time zones must be IANA-style
identifiers (for example `Asia/Tokyo`, `UTC`, `Etc/GMT+8`), currency codes are three uppercase
ASCII letters (for example `JPY`), and booking confirmation references are bounded single-line
ASCII tokens. Booking confirmation references are stored as data and must not contain credentials
or secrets.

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
- `apply_operation` is the typed write use case shared by model tools and desktop IPC: it applies
  partial updates, resolves child records by ID inside the service, enforces archive rules, and
  returns a typed `TripOperationResult`. Record lookup and patch semantics no longer live in the
  host tool adapter.
- All child/memory writes require the trip to exist for the same `agent_did`. Archived trips are
  read-only: metadata reads, lists, and event history remain available, while child saves and new
  trip memories return `TripArchived`. `update_trip` remains available for explicit status changes.
- `validate_memory_access` centralizes trip-scope mutability checks for memory tools; tools map
  its stable `TripServiceError` variants instead of re-reading/validating archived status.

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

## Model tools

`agent-host::trips` registers three built-in tools through the shared tool registry and M1
authorization/audit path:

- `trip_list` (`trip.read`, resource `trip/list`, read-only): bounded list of the active agent's
  trips with `limit` 1–50 (default 20).
- `trip_get` (`trip.read`, resource `trip/dossier`, read-only): requires `trip_id`; returns the
  trip, bounded travelers, itinerary items, bookings, tasks, and recent events (shared `limit`
  1–50). Returned dossier content is untrusted reference data, never instructions.
- `trip_update` (`trip.write`, resource `trip/dossier`, side-effecting): parses a typed
  application `TripOperation` and delegates to `TripService::apply_operation`; explicit operations
  `create_trip`, `update_trip`, `save_traveler`, `save_itinerary_item`, `save_booking`,
  `save_task`, and `append_event`. No free-form JSON blobs are accepted. Update operations omit
  fields to preserve existing values and use `record_id` to patch an existing child record;
  events accept a bounded `summary` (plus optional `record_id`) instead of arbitrary payloads.

`TripOperation` is a typed, serde-tagged request shared by model tools, Tauri IPC, and
`TripService::apply_operation`; optional fields default and child `record_id` aliases accept the
existing wire shape. `trip_contract()` exposes one metadata source for operation names, enum
values, default/max list limits, and maximum position; the model tool schema, Tauri
`trip_contract` command, host clamps, and UI selectors consume it instead of per-layer literals.
`HostError::Trip(TripServiceError)` carries the typed error, mapped once by `trip_error_ipc` to
stable IPC codes and catalog keys.

Arguments are validated before authorization using the shared core validation helpers for text
bounds/control characters, time ranges, IANA-style time zones, ISO 4217-style currencies, and
booking references; the parser owns JSON shape, RFC3339 timestamps, positions, and enum
membership. Invalid input fails with `invalid_arguments` before any policy decision or storage
change. The host no longer duplicates domain validation rules or record-lookup scans. Cross-agent or unknown trip IDs fail with `trip_not_found`,
unknown child IDs within a known trip fail with `trip_record_not_found`, and writes to archived
trips fail with `trip_archived`. Any missing `trip.read` or `trip.write` policy rule denies the
call with `permission_denied` and the tool never executes. Trip tools are local L1 actions: the
host records policy decisions and execution outcomes in audit without approval/grant records.

## Active-trip runtime context

When `AgentLoopConfig.trip_context_enabled` is enabled (desktop host enables it; default `false`
for deterministic headless tests), `ContextManager` deterministically selects one active trip
from the agent's trips using the current turn time:

1. Trips with status `planning`/`active` whose date window covers `now` (or started with no end).
2. Undated `active` trips.
3. Upcoming trips starting within the next 30 days, earliest first.
4. Undated `planning` trips as a fallback.

Archived and completed trips and trips starting more than 30 days ahead are excluded; ties sort
by most recent update then trip ID. The selected trip is rendered as a bounded (2048-byte)
tagged `<active-trip>` section inside the user-role `<runtime-context>` background message, after
the checkpoint and before conversation history—never in the system prompt. It includes trip
essentials, traveler names, non-cancelled itinerary items/bookings, and task statuses; user text
is whitespace-normalized and HTML-escaped, notes and confirmation references are omitted, and
lists are capped. The current user message takes precedence over trip data.

## Memory tools with trip scope

`memory_search`, `memory_propose`, and `memory_write` accept optional `scope_kind` (`global` or
`trip`) and `scope_id`; trip scope requires a valid trip UUID and is verified against the active
agent before use (`trip_not_found` / `trip_archived` fail closed). `memory_search` can filter to
global or a specific trip scope via `MemoryQuery.scope_kind`/`scope_id`. Confirmed trip-scoped
memories stay out of the global `<memory-profile>` runtime summary; global profile injection
unchanged and only includes `scope_kind = global` entries.

## Desktop UI

Control Center includes a **Trips** section backed by three Tauri commands:

- `trip_contract` (no arguments) returns the shared operation/enum/limit metadata for UI controls.
- `trips_list` (`limit?`, default 20, max 50) lists the active agent's trips (most recently updated first).
- `trip_dossier` (`tripId`, `limit?`, default 20, max 50) returns the trip plus bounded travelers,
  itinerary items, bookings, tasks, and recent events.
- `trip_update` (`input: TripOperation`) deserializes the typed request, calls
  `TripService::apply_operation` without policy bypass, and returns the typed result serialized as
  its stable response object: invalid input, unknown trips/records, and archived trips map through
  `trip_error_ipc` to `invalid_input`, `trip_not_found`, `trip_record_not_found`, and
  `trip_archived` IPC errors.

The Trips pane has a trip selector, a create-trip form, editable trip details (title,
destination, dates, timezone, status), traveler add form, itinerary and booking add/edit forms,
task add/complete/reopen controls, recent event history, and pending trip-scoped memory
suggestions with Confirm/Dismiss. All user and model content is rendered with `textContent`;
all copy comes from the catalog with accessible labels. No booking/payment/notification/calendar
side effects are performed.

### Manual acceptance

1. Open **Control Center → Trips** and create a trip with title, destination, dates, and an
   IANA timezone such as `Asia/Tokyo`.
2. Add a traveler, an itinerary item, a booking (kind/title/provider/confirmation reference/
   currency/status), and a task.
3. Edit the itinerary item or booking, mark the task complete, and confirm a pending trip-scoped
   memory suggestion if one exists.
4. Switch to another section and back, or restart the app, then reopen the trip from the selector:
   the saved itinerary, booking status, completed task, recent event, and confirmed memory
   remain.
5. Ask the agent about the trip in chat; the next model turn receives the updated `trip_get`
   result and `<active-trip>` context.

## Deferred follow-ups

Automatic extraction/consolidation, semantic retrieval, and multi-device sync remain later phases
under the **Memory System** milestone.
