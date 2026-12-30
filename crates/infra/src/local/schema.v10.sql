-- v10: 行程聚合（Trip Dossier）及子记录、追加式事件。
-- 行程聚合（Trip Dossier）：所有表以 agent_did 为前导键，子记录随行程级联删除。
CREATE TABLE trips (
    agent_did TEXT NOT NULL,
    trip_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, trip_id)
) STRICT;
CREATE INDEX trips_by_recency
    ON trips (agent_did, updated_seconds DESC, updated_nanos DESC, trip_id);

CREATE TABLE trip_travelers (
    agent_did TEXT NOT NULL,
    trip_id TEXT NOT NULL,
    traveler_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, trip_id, traveler_id),
    FOREIGN KEY (agent_did, trip_id) REFERENCES trips (agent_did, trip_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE trip_itinerary_items (
    agent_did TEXT NOT NULL,
    trip_id TEXT NOT NULL,
    itinerary_item_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    starts_at TEXT,
    position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 4294967295),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, trip_id, itinerary_item_id),
    FOREIGN KEY (agent_did, trip_id) REFERENCES trips (agent_did, trip_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX trip_itinerary_order
    ON trip_itinerary_items (agent_did, trip_id, starts_at, position, itinerary_item_id);

CREATE TABLE trip_bookings (
    agent_did TEXT NOT NULL,
    trip_id TEXT NOT NULL,
    booking_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    starts_at TEXT,
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, trip_id, booking_id),
    FOREIGN KEY (agent_did, trip_id) REFERENCES trips (agent_did, trip_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX trip_bookings_order
    ON trip_bookings (agent_did, trip_id, starts_at, booking_id);

CREATE TABLE trip_tasks (
    agent_did TEXT NOT NULL,
    trip_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    due_at TEXT,
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, trip_id, task_id),
    FOREIGN KEY (agent_did, trip_id) REFERENCES trips (agent_did, trip_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX trip_tasks_order
    ON trip_tasks (agent_did, trip_id, due_at, task_id);

CREATE TABLE trip_events (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    trip_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    created_at TEXT NOT NULL,
    UNIQUE (agent_did, event_id),
    FOREIGN KEY (agent_did, trip_id) REFERENCES trips (agent_did, trip_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX trip_events_by_trip
    ON trip_events (agent_did, trip_id, seq DESC);
