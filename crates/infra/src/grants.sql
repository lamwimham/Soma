CREATE TABLE grant_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    policy_revision TEXT,
    last_seen_micros INTEGER
) STRICT;
INSERT INTO grant_state (singleton) VALUES (1);

CREATE TABLE permission_grants (
    grant_id TEXT PRIMARY KEY,
    approval_nonce TEXT NOT NULL UNIQUE,
    evidence_id TEXT NOT NULL,
    policy_revision TEXT NOT NULL,
    binding_version INTEGER NOT NULL,
    binding_sha256 TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    agent_did TEXT NOT NULL,
    device_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL UNIQUE,
    action_id TEXT NOT NULL,
    resource_ref TEXT NOT NULL,
    plugin_id TEXT,
    artifact_sha256 TEXT,
    expires_at_micros INTEGER NOT NULL,
    remaining_uses INTEGER NOT NULL CHECK (remaining_uses BETWEEN 0 AND 255),
    max_uses INTEGER NOT NULL CHECK (max_uses BETWEEN 1 AND 255),
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
    consumed_attempt_id TEXT,
    consumed_at_micros INTEGER,
    CHECK ((plugin_id IS NULL) = (artifact_sha256 IS NULL)),
    CHECK ((remaining_uses = 0) = (consumed_attempt_id IS NOT NULL)),
    CHECK ((remaining_uses = 0) = (consumed_at_micros IS NOT NULL)),
    CHECK (remaining_uses <= max_uses),
    CHECK (consumed_attempt_id IS NULL OR consumed_attempt_id = attempt_id)
) STRICT;

CREATE TABLE revoked_grant_devices (
    device_id TEXT PRIMARY KEY
) STRICT;

CREATE TABLE revoked_grant_artifacts (
    plugin_id TEXT NOT NULL,
    artifact_sha256 TEXT NOT NULL,
    PRIMARY KEY (plugin_id, artifact_sha256)
) STRICT;

CREATE TABLE grant_consumptions (
    grant_id TEXT NOT NULL REFERENCES permission_grants(grant_id) ON DELETE RESTRICT,
    use_number INTEGER NOT NULL CHECK (use_number > 0),
    attempt_id TEXT NOT NULL,
    consumed_at_micros INTEGER NOT NULL,
    PRIMARY KEY (grant_id, use_number)
) STRICT;

PRAGMA user_version = 1;
