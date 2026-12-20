CREATE TABLE IF NOT EXISTS audit_record (
    seq INTEGER PRIMARY KEY NOT NULL CHECK (seq > 0),
    version INTEGER NOT NULL,
    event_id TEXT NOT NULL UNIQUE,
    agent_did TEXT NOT NULL,
    kind TEXT NOT NULL,
    recorded_at_micros INTEGER NOT NULL,
    request_id TEXT,
    execution_id TEXT,
    action_id TEXT,
    event_json BLOB NOT NULL,
    previous_hash TEXT NOT NULL CHECK (length(previous_hash) = 64),
    hash TEXT NOT NULL CHECK (length(hash) = 64)
);

CREATE INDEX IF NOT EXISTS audit_record_agent_seq ON audit_record (agent_did, seq);
CREATE INDEX IF NOT EXISTS audit_record_request
    ON audit_record (agent_did, request_id) WHERE request_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS audit_record_execution
    ON audit_record (agent_did, execution_id) WHERE execution_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS audit_record_action
    ON audit_record (agent_did, action_id) WHERE action_id IS NOT NULL;

-- 应用路径只能追加。完全控制本地文件的攻击者仍可移除触发器；哈希链与可信检查点
-- 负责让这种改写可检测，而不是阻止它发生。
CREATE TRIGGER IF NOT EXISTS audit_record_append_only_update
BEFORE UPDATE ON audit_record
BEGIN
    SELECT RAISE(ABORT, 'audit records are append-only');
END;

CREATE TRIGGER IF NOT EXISTS audit_record_append_only_delete
BEFORE DELETE ON audit_record
BEGIN
    SELECT RAISE(ABORT, 'audit records are append-only');
END;