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
