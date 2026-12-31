CREATE TABLE projects (
    agent_did TEXT NOT NULL,
    project_id TEXT NOT NULL,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    aliases TEXT NOT NULL DEFAULT '[]' CHECK (json_type(aliases) = 'array'),
    summary TEXT NOT NULL DEFAULT '',
    workspace_root TEXT,
    status TEXT NOT NULL CHECK (status IN ('draft', 'active', 'archived')),
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (agent_did, project_id)
) STRICT;

CREATE UNIQUE INDEX projects_default
    ON projects (agent_did) WHERE is_default = 1;
CREATE INDEX projects_recent
    ON projects (agent_did, updated_at DESC, project_id);

CREATE TABLE conversations (
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    started_at TEXT NOT NULL,
    project_id TEXT,
    role TEXT NOT NULL DEFAULT 'lead' CHECK (role IN ('lead', 'worker')),
    PRIMARY KEY (agent_did, conversation_id)
) STRICT;

CREATE INDEX conversations_by_project
    ON conversations (agent_did, project_id, started_at);

CREATE TABLE tasks (
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    input_message_id INTEGER NOT NULL,
    PRIMARY KEY (agent_did, conversation_id, task_id),
    FOREIGN KEY (agent_did, conversation_id) REFERENCES conversations,
    FOREIGN KEY (agent_did, conversation_id, input_message_id)
        REFERENCES conversation_messages (agent_did, conversation_id, message_id)
) STRICT;

CREATE TABLE executions (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    previous_execution_id TEXT,
    revision INTEGER NOT NULL CHECK (revision BETWEEN 0 AND 4294967295),
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'failed', 'cancelled', 'timed_out', 'interrupted')),
    started_at TEXT NOT NULL,
    ended_at TEXT,
    CHECK ((state = 'running') = (ended_at IS NULL)),
    UNIQUE (agent_did, conversation_id, execution_id),
    UNIQUE (agent_did, request_id),
    FOREIGN KEY (agent_did, conversation_id, task_id) REFERENCES tasks,
    FOREIGN KEY (agent_did, conversation_id, previous_execution_id)
        REFERENCES executions (agent_did, conversation_id, execution_id)
) STRICT;

CREATE UNIQUE INDEX executions_one_active
    ON executions (agent_did, conversation_id) WHERE state = 'running';
CREATE INDEX executions_latest ON executions (agent_did, conversation_id, seq DESC);

CREATE TABLE conversation_messages (
    message_id INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
    source TEXT CHECK (source IS NULL OR (role = 'user' AND source = 'user-question-reply')),
    text TEXT,
    blocks TEXT CHECK (blocks IS NULL OR json_type(blocks) = 'array'),
    created_at TEXT NOT NULL,
    CHECK (role <> 'user' OR text IS NOT NULL),
    UNIQUE (agent_did, conversation_id, message_id),
    UNIQUE (agent_did, conversation_id, execution_id, message_id),
    FOREIGN KEY (agent_did, conversation_id, execution_id)
        REFERENCES executions (agent_did, conversation_id, execution_id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE tool_calls (
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    message_id INTEGER NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    call_id TEXT NOT NULL CHECK (length(call_id) > 0),
    tool_name TEXT NOT NULL CHECK (length(tool_name) > 0),
    arguments TEXT NOT NULL CHECK (json_type(arguments) = 'object'),
    outcome TEXT NOT NULL CHECK (json_type(outcome) = 'object'),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    PRIMARY KEY (agent_did, conversation_id, message_id, position),
    UNIQUE (agent_did, conversation_id, execution_id, call_id),
    FOREIGN KEY (agent_did, conversation_id, execution_id, message_id)
        REFERENCES conversation_messages (agent_did, conversation_id, execution_id, message_id)
) STRICT;

CREATE TABLE memory_items (
    agent_did TEXT NOT NULL,
    memory_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK (json_type(record) = 'object'),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, memory_id)
) STRICT;
CREATE INDEX memory_by_recency
    ON memory_items (agent_did, updated_seconds DESC, updated_nanos DESC, memory_id);

CREATE VIRTUAL TABLE memory_fts USING fts5(
    content,
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER memory_items_fts_insert AFTER INSERT ON memory_items BEGIN
    INSERT INTO memory_fts (rowid, content)
    VALUES (new.rowid, COALESCE(json_extract(new.record, '$.content'), ''));
END;
CREATE TRIGGER memory_items_fts_delete AFTER DELETE ON memory_items BEGIN
    DELETE FROM memory_fts WHERE rowid = old.rowid;
END;
CREATE TRIGGER memory_items_fts_update AFTER UPDATE ON memory_items BEGIN
    DELETE FROM memory_fts WHERE rowid = old.rowid;
    INSERT INTO memory_fts (rowid, content)
    VALUES (new.rowid, COALESCE(json_extract(new.record, '$.content'), ''));
END;

CREATE TABLE tool_attempts (
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    call_id TEXT NOT NULL CHECK (length(call_id) > 0),
    tool_name TEXT NOT NULL CHECK (length(tool_name) > 0),
    started_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'confirmed')),
    outcome TEXT CHECK (outcome IS NULL OR json_type(outcome) = 'object'),
    PRIMARY KEY (agent_did, conversation_id, execution_id, call_id),
    CHECK ((state = 'pending') = (outcome IS NULL)),
    FOREIGN KEY (agent_did, conversation_id, execution_id)
        REFERENCES executions (agent_did, conversation_id, execution_id)
) STRICT;

CREATE TABLE compaction_checkpoints (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    checkpoint_id TEXT NOT NULL,
    previous_checkpoint_id TEXT,
    execution_id TEXT,
    shadowed_from_message_id INTEGER NOT NULL,
    shadowed_to_message_id INTEGER NOT NULL,
    summary TEXT NOT NULL CHECK (length(summary) > 0),
    summary_bytes INTEGER NOT NULL CHECK (summary_bytes > 0),
    model TEXT NOT NULL CHECK (length(model) > 0),
    prompt_version INTEGER NOT NULL CHECK (prompt_version >= 1),
    input_tokens INTEGER,
    output_tokens INTEGER,
    created_at TEXT NOT NULL,
    CHECK (shadowed_from_message_id <= shadowed_to_message_id),
    UNIQUE (agent_did, conversation_id, checkpoint_id),
    FOREIGN KEY (agent_did, conversation_id) REFERENCES conversations
) STRICT;

CREATE INDEX compaction_latest
    ON compaction_checkpoints (agent_did, conversation_id, seq DESC);

CREATE TABLE user_questions (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    question_id TEXT NOT NULL,
    project_id TEXT,
    conversation_id TEXT NOT NULL,
    turn_id TEXT,
    source TEXT NOT NULL CHECK (source IN ('lead', 'worker', 'system')),
    kind TEXT NOT NULL CHECK (kind IN ('clarification', 'choice')),
    prompt TEXT NOT NULL CHECK (length(trim(prompt)) > 0),
    options TEXT NOT NULL CHECK (json_type(options) = 'array'),
    allow_free_text INTEGER NOT NULL CHECK (allow_free_text IN (0, 1)),
    blocking INTEGER NOT NULL CHECK (blocking IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('pending', 'answered', 'declined', 'expired', 'cancelled')),
    answer TEXT CHECK (answer IS NULL OR json_type(answer) = 'object'),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    answered_at TEXT,
    expires_at TEXT,
    consumed_at TEXT,
    UNIQUE (agent_did, question_id),
    FOREIGN KEY (agent_did, conversation_id)
        REFERENCES conversations (agent_did, conversation_id)
) STRICT;

CREATE INDEX questions_by_session
    ON user_questions (agent_did, conversation_id, created_at);
CREATE INDEX questions_by_status
    ON user_questions (agent_did, status, created_at);
CREATE TABLE question_batches (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    project_id TEXT,
    batch_id TEXT NOT NULL,
    origin_turn_id TEXT NOT NULL,
    blocking INTEGER NOT NULL CHECK (blocking IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('open', 'submitted', 'expired', 'cancelled')),
    revision INTEGER NOT NULL CHECK (revision BETWEEN 0 AND 4294967295),
    questions TEXT NOT NULL CHECK (json_type(questions) = 'array'),
    answers TEXT NOT NULL CHECK (json_type(answers) = 'object'),
    created_at TEXT NOT NULL,
    expires_at TEXT,
    UNIQUE (agent_did, batch_id),
    FOREIGN KEY (agent_did, conversation_id, origin_turn_id)
        REFERENCES tasks (agent_did, conversation_id, task_id)
) STRICT;

CREATE INDEX question_batches_by_project
    ON question_batches (agent_did, project_id) WHERE status = 'open';
CREATE INDEX question_batches_by_session
    ON question_batches (agent_did, conversation_id, seq DESC);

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

-- v11: 会话历史/压缩摘要的 FTS5 索引。消息使用正 rowid=message_id，checkpoint 使用负 rowid=-seq。
CREATE VIRTUAL TABLE session_fts USING fts5(
    content,
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER conversation_messages_session_fts_insert AFTER INSERT ON conversation_messages BEGIN
    INSERT INTO session_fts (rowid, content)
    SELECT new.message_id, new.text
    WHERE new.text IS NOT NULL AND length(trim(new.text)) > 0;
END;
CREATE TRIGGER conversation_messages_session_fts_delete AFTER DELETE ON conversation_messages BEGIN
    DELETE FROM session_fts WHERE rowid = old.message_id;
END;
CREATE TRIGGER compaction_checkpoints_session_fts_insert AFTER INSERT ON compaction_checkpoints BEGIN
    INSERT INTO session_fts (rowid, content)
    VALUES (-new.seq, new.summary);
END;
CREATE TRIGGER compaction_checkpoints_session_fts_delete AFTER DELETE ON compaction_checkpoints BEGIN
    DELETE FROM session_fts WHERE rowid = -old.seq;
END;

-- v12: 本地可选 embedding 向量存储（按引用删除时级联清理）。
CREATE TABLE memory_embeddings (
    agent_did TEXT NOT NULL,
    memory_id TEXT NOT NULL,
    model TEXT NOT NULL CHECK (length(model) > 0),
    vector BLOB NOT NULL,
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 1999999999),
    PRIMARY KEY (agent_did, memory_id, model),
    FOREIGN KEY (agent_did, memory_id) REFERENCES memory_items (agent_did, memory_id) ON DELETE CASCADE
) STRICT;
-- v13: 记忆同步变更日志、删除墓碑、密文 outbox 与设备游标状态。

CREATE TABLE IF NOT EXISTS memory_sync_changes (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    memory_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    origin_device_id TEXT,
    changed_at TEXT NOT NULL,
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    record TEXT NOT NULL CHECK (json_type(record) = 'object')
) STRICT;
CREATE INDEX IF NOT EXISTS memory_sync_changes_by_agent
    ON memory_sync_changes (agent_did, seq);

CREATE TABLE IF NOT EXISTS memory_sync_tombstones (
    agent_did TEXT NOT NULL,
    memory_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    origin_device_id TEXT,
    deleted_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (agent_did, memory_id)
) STRICT;

CREATE TABLE IF NOT EXISTS memory_sync_outbox (
    seq INTEGER PRIMARY KEY,
    agent_did TEXT NOT NULL,
    device_id TEXT NOT NULL,
    envelope_id TEXT NOT NULL UNIQUE,
    document_id TEXT NOT NULL,
    ciphertext BLOB NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'acked')),
    created_at TEXT NOT NULL,
    acked_at TEXT,
    CHECK ((state = 'acked') = (acked_at IS NOT NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS memory_sync_outbox_pending
    ON memory_sync_outbox (agent_did, device_id, state, seq);

CREATE TABLE IF NOT EXISTS memory_sync_state (
    agent_did TEXT NOT NULL,
    device_id TEXT NOT NULL,
    last_change_seq INTEGER NOT NULL DEFAULT 0,
    last_pull_cursor INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (agent_did, device_id)
) STRICT;

-- 仅符合选择性同步规则的条目进入变更日志；记录本身已脱敏。
CREATE TRIGGER IF NOT EXISTS memory_sync_changes_insert AFTER INSERT ON memory_items
WHEN COALESCE(json_extract(new.record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
 AND COALESCE(json_extract(new.record, '$.scope_kind'), 'global') IN ('global', 'project', 'trip')
 AND COALESCE(json_extract(new.record, '$.sensitivity'), 'normal') <> 'secret_ref'
 AND COALESCE(json_extract(new.record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
BEGIN
    INSERT INTO memory_sync_changes
        (agent_did, memory_id, revision, origin_device_id, changed_at, deleted, record)
    VALUES (
        new.agent_did,
        new.memory_id,
        COALESCE(json_extract(new.record, '$.revision'), 0),
        json_extract(new.record, '$.origin_device_id'),
        COALESCE(json_extract(new.record, '$.updated_at'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
        0,
        new.record
    );

END;

CREATE TABLE IF NOT EXISTS memory_maintenance_jobs (
    job_id TEXT PRIMARY KEY,
    agent_did TEXT NOT NULL,
    checkpoint_id TEXT NOT NULL,
    summary TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'failed', 'completed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    available_at TEXT NOT NULL,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (agent_did, checkpoint_id)
);

CREATE INDEX IF NOT EXISTS memory_maintenance_jobs_ready
    ON memory_maintenance_jobs (agent_did, state, available_at, created_at);

CREATE TRIGGER IF NOT EXISTS memory_sync_changes_update AFTER UPDATE ON memory_items
WHEN COALESCE(json_extract(new.record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
 AND COALESCE(json_extract(new.record, '$.scope_kind'), 'global') IN ('global', 'project', 'trip')
 AND COALESCE(json_extract(new.record, '$.sensitivity'), 'normal') <> 'secret_ref'
 AND COALESCE(json_extract(new.record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
 -- 使用统计（last_used_at/use_count）是本地行为，不产生同步流量。
 AND json_remove(new.record, '$.last_used_at', '$.use_count')
     <> json_remove(old.record, '$.last_used_at', '$.use_count')
BEGIN
    INSERT INTO memory_sync_changes
        (agent_did, memory_id, revision, origin_device_id, changed_at, deleted, record)
    VALUES (
        new.agent_did,
        new.memory_id,
        COALESCE(json_extract(new.record, '$.revision'), 0),
        json_extract(new.record, '$.origin_device_id'),
        COALESCE(json_extract(new.record, '$.updated_at'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
        0,
        new.record
    );
END;

-- 条目从可同步范围移出（如敏感级别提升）时产生删除变更，避免远端保留旧副本。
CREATE TRIGGER IF NOT EXISTS memory_sync_changes_withdraw AFTER UPDATE ON memory_items
WHEN COALESCE(json_extract(old.record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
 AND COALESCE(json_extract(old.record, '$.scope_kind'), 'global') IN ('global', 'project', 'trip')
 AND COALESCE(json_extract(old.record, '$.sensitivity'), 'normal') <> 'secret_ref'
 AND COALESCE(json_extract(old.record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
 AND NOT (
     COALESCE(json_extract(new.record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
     AND COALESCE(json_extract(new.record, '$.scope_kind'), 'global') IN ('global', 'project', 'trip')
     AND COALESCE(json_extract(new.record, '$.sensitivity'), 'normal') <> 'secret_ref'
     AND COALESCE(json_extract(new.record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
 )
BEGIN
    INSERT INTO memory_sync_changes
        (agent_did, memory_id, revision, origin_device_id, changed_at, deleted, record)
    VALUES (
        old.agent_did,
        old.memory_id,
        COALESCE(json_extract(old.record, '$.revision'), 0) + 1,
        json_extract(old.record, '$.origin_device_id'),
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
        1,
        json_object('memory_id', old.memory_id)
    );
    INSERT INTO memory_sync_tombstones
        (agent_did, memory_id, revision, origin_device_id, deleted_at, updated_at)
    VALUES (
        old.agent_did,
        old.memory_id,
        COALESCE(json_extract(old.record, '$.revision'), 0) + 1,
        json_extract(old.record, '$.origin_device_id'),
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    )
    ON CONFLICT (agent_did, memory_id) DO UPDATE SET
        revision = excluded.revision,
        origin_device_id = excluded.origin_device_id,
        deleted_at = excluded.deleted_at,
        updated_at = excluded.updated_at;
END;

CREATE TRIGGER IF NOT EXISTS memory_sync_changes_delete AFTER DELETE ON memory_items
WHEN COALESCE(json_extract(old.record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
 AND COALESCE(json_extract(old.record, '$.scope_kind'), 'global') IN ('global', 'project', 'trip')
 AND COALESCE(json_extract(old.record, '$.sensitivity'), 'normal') <> 'secret_ref'
 AND COALESCE(json_extract(old.record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
BEGIN
    INSERT INTO memory_sync_changes
        (agent_did, memory_id, revision, origin_device_id, changed_at, deleted, record)
    VALUES (
        old.agent_did,
        old.memory_id,
        COALESCE(json_extract(old.record, '$.revision'), 0) + 1,
        json_extract(old.record, '$.origin_device_id'),
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
        1,
        json_object('memory_id', old.memory_id)
    );
    INSERT INTO memory_sync_tombstones
        (agent_did, memory_id, revision, origin_device_id, deleted_at, updated_at)
    VALUES (
        old.agent_did,
        old.memory_id,
        COALESCE(json_extract(old.record, '$.revision'), 0) + 1,
        json_extract(old.record, '$.origin_device_id'),
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    )
    ON CONFLICT (agent_did, memory_id) DO UPDATE SET
        revision = excluded.revision,
        origin_device_id = excluded.origin_device_id,
        deleted_at = excluded.deleted_at,
        updated_at = excluded.updated_at;
END;

-- 回填既有可同步条目；NOT EXISTS 保证重复迁移或纯新增迁移幂等。
INSERT INTO memory_sync_changes
    (agent_did, memory_id, revision, origin_device_id, changed_at, deleted, record)
SELECT
    m.agent_did,
    m.memory_id,
    COALESCE(json_extract(m.record, '$.revision'), 0),
    json_extract(m.record, '$.origin_device_id'),
    COALESCE(json_extract(m.record, '$.updated_at'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    0,
    m.record
FROM memory_items m
WHERE COALESCE(json_extract(m.record, '$.provenance.type'), '') IN ('user_authored', 'agent_confirmed')
  AND COALESCE(json_extract(m.record, '$.scope_kind'), 'global') IN ('global', 'project', 'trip')
  AND COALESCE(json_extract(m.record, '$.sensitivity'), 'normal') <> 'secret_ref'
  AND COALESCE(json_extract(m.record, '$.status'), 'active') IN ('active', 'archived', 'superseded')
  AND NOT EXISTS (
      SELECT 1 FROM memory_sync_changes c
      WHERE c.agent_did = m.agent_did AND c.memory_id = m.memory_id
  );
