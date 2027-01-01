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
