-- v14: 同步触发器默认关闭，只有显式启用同步的设备才记录变更并回填既有条目；
-- 同时清理 v13 未接入运行时期间累积的本地同步日志。sync_eligible 生成列由迁移执行器幂等补齐。
CREATE TABLE IF NOT EXISTS memory_sync_enabled (
    agent_did TEXT PRIMARY KEY,
    enabled_at TEXT NOT NULL
) STRICT;

DROP TRIGGER IF EXISTS memory_sync_changes_insert;
DROP TRIGGER IF EXISTS memory_sync_changes_update;
DROP TRIGGER IF EXISTS memory_sync_changes_withdraw;
DROP TRIGGER IF EXISTS memory_sync_changes_delete;

CREATE TRIGGER memory_sync_changes_insert AFTER INSERT ON memory_items
WHEN new.sync_eligible = 1
 AND EXISTS (SELECT 1 FROM memory_sync_enabled WHERE agent_did = new.agent_did)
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

CREATE TRIGGER memory_sync_changes_update AFTER UPDATE ON memory_items
WHEN new.sync_eligible = 1
 AND EXISTS (SELECT 1 FROM memory_sync_enabled WHERE agent_did = new.agent_did)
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
CREATE TRIGGER memory_sync_changes_withdraw AFTER UPDATE ON memory_items
WHEN old.sync_eligible = 1
 AND new.sync_eligible = 0
 AND EXISTS (SELECT 1 FROM memory_sync_enabled WHERE agent_did = old.agent_did)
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

CREATE TRIGGER memory_sync_changes_delete AFTER DELETE ON memory_items
WHEN old.sync_eligible = 1
 AND EXISTS (SELECT 1 FROM memory_sync_enabled WHERE agent_did = old.agent_did)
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

-- v13 运行时未接线，清理未被任何同步设备消费的日志/状态，避免升级后残留无主数据。
DELETE FROM memory_sync_changes;
DELETE FROM memory_sync_outbox;
DELETE FROM memory_sync_tombstones;
DELETE FROM memory_sync_state;
DELETE FROM memory_sync_enabled;
